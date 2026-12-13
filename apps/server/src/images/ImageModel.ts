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

export class ImageFailed extends Schema.TaggedError<ImageFailed, { readonly brand: unique symbol }>()("ImageFailed", { reason: Schema.String }) {}

const encodeSpec = Schema.encodeEffect(Schema.fromJsonString(AcpSpec))
const failed = (reason: string) => new ImageFailed({ reason })
const lastLine = (text: string): string => text.trim().split("\n").at(-1)?.trim().slice(0, 300) ?? ""

export type GeneratedFile = { readonly bytes: Uint8Array; readonly extension: string }
export type SourceImage = { readonly bytes: Uint8Array; readonly extension: "png" | "jpg" | "webp" | "gif" }

export class ImageModel extends Context.Service<ImageModel>()("huntaway-server/images/ImageModel", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const proc = yield* Proc
    const fs = yield* FileSystem.FileSystem
    const configs = yield* AgentConfigRepo
    const tasks = yield* TaskRepo
    const slots = yield* Semaphore.make(3)

    const runsAgents = config.exe !== null && !config.noAgents
    const hostHasCli = onPath(fs, config.path, config.antigravityBin)

    const accountOf = Effect.fnUntraced(function* (task: Task) {
      const project = task.project_id === null ? null : yield* tasks.project(task.project_id)
      for (const id of yield* tasks.configs(task.profile_id, project)) {
        const row = Option.getOrNull(yield* configs.get(id))
        if (row !== null && isAntigravity(row)) return Option.some<AgentConfigRow | null>(row)
      }
      return (yield* hostHasCli) ? Option.some<AgentConfigRow | null>(null) : Option.none<AgentConfigRow | null>()
    })

    const ask = Effect.fnUntraced(function* (
      exe: string,
      account: AgentConfigRow | null,
      prompt: string,
      aspect: AspectRatio | null,
      source: SourceImage | null,
    ) {
      const dir = yield* fs.makeTempDirectoryScoped({ directory: config.tmpDir, prefix: "huntaway-image-" })
      let stdin: string
      if (source === null) {
        stdin = imagePrompt(prompt, aspect)
      } else {
        const sourcePath = `${dir}/source.${source.extension}`
        yield* fs.writeFile(sourcePath, source.bytes)
        stdin = editPrompt(sourcePath, prompt, aspect)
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
        timeout: "5 minutes",
        env: { ...config.agentEnv, ...(account === null ? {} : acpHomeEnv(account, config.home)) },
        stdin,
      })
    })

    const imagesIn = Effect.fnUntraced(function* (folder: string) {
      const names = yield* fs.readDirectory(folder).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
      return (yield* Effect.forEach(
        names.filter((n) => /\.(?:png|jpe?g|webp|gif)$/i.test(n)),
        (name) =>
          fs.stat(`${folder}/${name}`).pipe(
            Effect.map((info) => [
              { name, path: `${folder}/${name}`, size: Number(info.size), modified: Option.match(info.mtime, { onNone: () => 0, onSome: (t) => t.getTime() }) },
            ]),
            Effect.orElseSucceed(() => []),
          ),
        { concurrency: 4 },
      )).flat()
    })

    const run = Effect.fn("ImageModel.run")(function* (task: Task, prompt: string, aspect: AspectRatio | null, source: SourceImage | null) {
      const account = yield* accountOf(task)
      if (config.exe === null || config.noAgents || Option.isNone(account))
        return yield* failed("This host has no Antigravity CLI (agy) to generate images with.")
      const row = account.value
      const out = yield* Effect.scoped(ask(config.exe, row, prompt, aspect, source)).pipe(
        Effect.mapError((e) => failed(`Antigravity couldn't be asked: ${e._tag === "ProcFailed" ? e.reason : e.message}`)),
      )
      if (out.code === 3) return yield* failed(`${signInReason(row?.command ?? null)} on the board's host.`)
      const turn = readTurn(out.stdout)
      if (out.code !== 0 || turn.error !== null || turn.session === null)
        return yield* failed(`Antigravity failed: ${turn.error ?? (lastLine(out.stderr) || `it exited with ${out.code}`)}`)
      const own = `${config.home}/.gemini`
      const files = yield* Effect.forEach(sessionFolders(turn.session, row === null ? [own] : [configDir(row, config.home), own]), imagesIn, { concurrency: 1 })
      const file = pickImage(files.flat(), turn.reply)
      if (file === null) return yield* failed(`Antigravity made no image. It said: ${turn.reply.slice(0, 500) || "(nothing)"}`)
      if (file.size > MAX_BYTES) return yield* failed(`The image is larger than ${MAX_BYTES / 1024 / 1024} MB.`)
      const bytes = yield* fs.readFile(file.path).pipe(Effect.mapError((e) => failed(`The image couldn't be read: ${e.message}`)))
      const extension = imageExtension(bytes)
      if (extension === null) return yield* failed(`What Antigravity saved (${file.name}) isn't an image.`)
      return { bytes, extension }
    })

    return {
      available: (task: Task) => (runsAgents ? Effect.map(accountOf(task), Option.isSome) : Effect.succeed(false)),
      installed: runsAgents
        ? Effect.flatMap(hostHasCli, (cli) => (cli ? Effect.succeed(true) : Effect.map(configs.list, (all) => all.some(isAntigravity))))
        : Effect.succeed(false),
      generate: (task: Task, prompt: string, aspect: AspectRatio | null): Effect.Effect<GeneratedFile, ImageFailed> =>
        Semaphore.withPermits(slots, 1)(run(task, prompt, aspect, null)),
      edit: (task: Task, source: SourceImage, prompt: string, aspect: AspectRatio | null): Effect.Effect<GeneratedFile, ImageFailed> =>
        Semaphore.withPermits(slots, 1)(run(task, prompt, aspect, source)),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
