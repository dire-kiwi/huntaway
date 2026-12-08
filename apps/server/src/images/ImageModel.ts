import { Context, Effect, FileSystem, Layer, Option, Schema, Semaphore } from "effect"
import type { AspectRatio, Task } from "@huntaway/contracts"
import { commandLine, DEFAULT_ACP_ARGS, isAntigravity } from "@huntaway/shared"
import { signInReason } from "../agents/AcpQueries.ts"
import { acpHomeEnv, configDir } from "../agents/configEnv.ts"
import { AcpSpec } from "../agents/acp/spec.ts"
import { onPath } from "../platform/onPath.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { MAX_BYTES } from "../tasks/Attachments.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { editPrompt, imageExtension, imagePrompt, pickImage, readTurn, sessionFolders } from "./antigravity.ts"

// HE-148: images from an Antigravity account, whatever agent the task asking runs on (docs/plan/07-agents.md, Generated
// images). One turn of Antigravity through the board's ACP adapter (`huntaway acp-run`, as `AcpQueriesLive` asks for its
// models), in a temp folder of its own, with no MCP servers; the adapter refuses anything it asks permission for. The
// image is then read from the conversation's folder.

/** No image was made: why, as the agent is told. */
export class ImageFailed extends Schema.TaggedError<ImageFailed, { readonly brand: unique symbol }>()("ImageFailed", { reason: Schema.String }) {}

/** How long one image may take (some 30 seconds is usual; Antigravity tries up to three times). */
const TIMEOUT = "5 minutes"
/** How many are made at a time on this host: each is an agent of its own. */
const AT_ONCE = 3
/** `acp-run`'s exit code for an agent that isn't signed in. */
const SIGNED_OUT = 3

const encodeSpec = Schema.encodeEffect(Schema.fromJsonString(AcpSpec))
const failed = (reason: string) => new ImageFailed({ reason })
const lastLine = (text: string): string => text.trim().split("\n").at(-1)?.trim().slice(0, 300) ?? ""

/** The Antigravity account a task's images come from: a config of its project's or profile's, or the host's own CLI (null). */
type Account = AgentConfigRow | null

export interface GeneratedFile {
  readonly bytes: Uint8Array
  readonly extension: string
}

/** An image staged in the Antigravity turn's working directory to be edited (HE-153). */
export interface SourceImage {
  readonly bytes: Uint8Array
  readonly extension: "png" | "jpg" | "webp" | "gif"
}

export interface ImageModelShape {
  /**
   * Whether `task` can have images made: its project or profile has an Antigravity config, or this host has the CLI.
   * The agent it runs on doesn't matter.
   */
  readonly available: (task: Task) => Effect.Effect<boolean>
  /** Whether any task here might: what decides if runs get the server at all. */
  readonly installed: Effect.Effect<boolean>
  readonly generate: (task: Task, prompt: string, aspect: AspectRatio | null) => Effect.Effect<GeneratedFile, ImageFailed>
  readonly edit: (task: Task, source: SourceImage, prompt: string, aspect: AspectRatio | null) => Effect.Effect<GeneratedFile, ImageFailed>
}

export class ImageModel extends Context.Service<ImageModel, ImageModelShape>()("huntaway-server/images/ImageModel") {
  static readonly layer = Layer.effect(
    ImageModel,
    Effect.gen(function* () {
      const config = yield* ServerConfig
      const proc = yield* Proc
      const fs = yield* FileSystem.FileSystem
      const configs = yield* AgentConfigRepo
      const tasks = yield* TaskRepo
      const slots = yield* Semaphore.make(AT_ONCE)

      const runsAgents = config.exe !== null && !config.noAgents
      const hostHasCli = onPath(fs, config.path, config.antigravityBin)

      /** The task's account; none when neither it nor the host has one. */
      const accountOf = Effect.fnUntraced(function* (task: Task) {
        const project = task.project_id === null ? null : yield* tasks.project(task.project_id)
        for (const id of yield* tasks.configs(task.profile_id, project)) {
          const row = Option.getOrNull(yield* configs.get(id))
          if (row !== null && isAntigravity(row)) return Option.some<Account>(row)
        }
        return (yield* hostHasCli) ? Option.some<Account>(null) : Option.none<Account>()
      })

      /** One turn of Antigravity: what it printed. With `source`, the image is staged in the turn's temp dir first. */
      const ask = Effect.fnUntraced(function* (exe: string, account: Account, prompt: string, aspect: AspectRatio | null, source: SourceImage | null) {
        const dir = yield* fs.makeTempDirectoryScoped({ directory: config.tmpDir, prefix: "huntaway-image-" })
        let text: string
        if (source === null) {
          text = imagePrompt(prompt, aspect)
        } else {
          const sourcePath = `${dir}/source.${source.extension}`
          yield* fs.writeFile(sourcePath, source.bytes)
          text = editPrompt(sourcePath, prompt, aspect)
        }
        const { program, args } = account === null ? { program: config.antigravityBin, args: DEFAULT_ACP_ARGS } : commandLine(account.command)
        const spec: AcpSpec = {
          cwd: dir,
          program,
          args,
          session_id: null,
          model: null,
          effort: null,
          mode: "default",
          system_prompt: "",
          input: false,
          requests_on_output: false,
          mcp_servers: [],
        }
        yield* fs.writeFileString(`${dir}/spec.json`, yield* Effect.orDie(encodeSpec(spec)))
        return yield* proc.run(exe, ["acp-run", `${dir}/spec.json`], {
          cwd: dir,
          timeout: TIMEOUT,
          env: { ...config.agentEnv, ...(account === null ? {} : acpHomeEnv(account, config.home)) },
          stdin: text,
        })
      })

      /** The images in a folder (not in those inside it), with when each was written. */
      const imagesIn = Effect.fnUntraced(function* (folder: string) {
        const names = yield* fs.readDirectory(folder).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
        const found = yield* Effect.forEach(
          names.filter((n) => /\.(?:png|jpe?g|webp|gif)$/i.test(n)),
          (name) =>
            fs.stat(`${folder}/${name}`).pipe(
              Effect.map((info) => [
                {
                  name,
                  path: `${folder}/${name}`,
                  size: Number(info.size),
                  modified: Option.match(info.mtime, { onNone: () => 0, onSome: (t) => t.getTime() }),
                },
              ]),
              Effect.orElseSucceed(() => []),
            ),
          { concurrency: 4 },
        )
        return found.flat()
      })

      const run = Effect.fn("ImageModel.run")(function* (task: Task, prompt: string, aspect: AspectRatio | null, source: SourceImage | null) {
        const account = yield* accountOf(task)
        if (config.exe === null || config.noAgents || Option.isNone(account))
          return yield* failed("This host has no Antigravity CLI (agy) to generate images with.")
        const row = account.value
        const out = yield* Effect.scoped(ask(config.exe, row, prompt, aspect, source)).pipe(
          Effect.mapError((e) => failed(`Antigravity couldn't be asked: ${e._tag === "ProcFailed" ? e.reason : e.message}`)),
        )
        if (out.code === SIGNED_OUT) return yield* failed(`${signInReason(row?.command ?? null)} on the board's host.`)
        const turn = readTurn(out.stdout)
        if (out.code !== 0 || turn.error !== null || turn.session === null)
          return yield* failed(`Antigravity failed: ${turn.error ?? (lastLine(out.stderr) || `it exited with ${out.code}`)}`)
        const own = `${config.home}/.gemini`
        const folders = sessionFolders(turn.session, row === null ? [own] : [configDir(row, config.home), own])
        const files = yield* Effect.forEach(folders, imagesIn, { concurrency: 1 })
        const file = pickImage(files.flat(), turn.reply)
        if (file === null) return yield* failed(`Antigravity made no image. It said: ${turn.reply.slice(0, 500) || "(nothing)"}`)
        if (file.size > MAX_BYTES) return yield* failed(`The image is larger than ${MAX_BYTES / 1024 / 1024} MB.`)
        const bytes = yield* fs.readFile(file.path).pipe(Effect.mapError((e) => failed(`The image couldn't be read: ${e.message}`)))
        const extension = imageExtension(bytes)
        if (extension === null) return yield* failed(`What Antigravity saved (${file.name}) isn't an image.`)
        return { bytes, extension }
      })

      return ImageModel.of({
        available: (task) => (runsAgents ? Effect.map(accountOf(task), Option.isSome) : Effect.succeed(false)),
        installed: runsAgents
          ? Effect.flatMap(hostHasCli, (cli) => (cli ? Effect.succeed(true) : Effect.map(configs.list, (all) => all.some(isAntigravity))))
          : Effect.succeed(false),
        generate: (task, prompt, aspect) => Semaphore.withPermits(slots, 1)(run(task, prompt, aspect, null)),
        edit: (task, source, prompt, aspect) => Semaphore.withPermits(slots, 1)(run(task, prompt, aspect, source)),
      })
    }),
  )
}
