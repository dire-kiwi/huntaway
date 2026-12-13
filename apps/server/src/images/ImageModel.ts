import { Context, Effect, FileSystem, Layer, Option, Schema, Semaphore } from "effect"
import { Base64 } from "effect/encoding"
import { ChildProcessSpawner } from "effect/process"
import type { AspectRatio, ImageGenerator, Task } from "@huntaway/contracts"
import { commandLine, DEFAULT_ACP_ARGS, isAntigravity } from "@huntaway/shared"
import { signInReason } from "../agents/AcpQueries.ts"
import { AcpSpec } from "../agents/acp/spec.ts"
import { field, strField } from "../agents/codex/items.ts"
import { appServer, errorText } from "../agents/codex/rpc.ts"
import { acpHomeEnv, configDir } from "../agents/configEnv.ts"
import { onPath } from "../platform/onPath.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig, VERSION } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { MAX_BYTES } from "../tasks/Attachments.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { editPrompt, imageExtension, imagePrompt, pickImage, readTurn, sessionFolders } from "./antigravity.ts"
import {
  CODEX_BASE_INSTRUCTIONS,
  codexEditPrompt,
  codexImagePrompt,
  disabledMcpServers,
  isCodexSignedOut,
  orderedGenerators,
  parseCodexImageItem,
  pickCodexImage,
  pickGenerator,
} from "./codex.ts"
import type { CodexImageItem } from "./codex.ts"

// HE-148 / HE-167: images generated with either Antigravity (`agy` via `huntaway acp-run`) or GPT Image (`codex` via
// `codex app-server`'s built-in `image_generation` tool), whatever agent the task asking runs on
// (docs/plan/07-agents.md, Generated images). Each runs in a temp folder of its own with no MCP servers and no shell or
// approval access.

/** No image was made: why, as the agent is told. */
export class ImageFailed extends Schema.TaggedError<ImageFailed, { readonly brand: unique symbol }>()("ImageFailed", { reason: Schema.String }) {}

/** How long one image may take (some 20-60 seconds is usual; backends may retry internally). */
const TIMEOUT = "5 minutes"
/** How many are made at a time on this host: each spawns an agent process of its own. */
const AT_ONCE = 3
/** `acp-run`'s exit code for an agent that isn't signed in. */
const SIGNED_OUT = 3
/** Upper bound on base64 text length before decoding into bytes (`MAX_BYTES`). */
const MAX_BASE64 = Math.ceil((MAX_BYTES * 4) / 3) + 4

const encodeSpec = Schema.encodeEffect(Schema.fromJsonString(AcpSpec))
const failed = (reason: string) => new ImageFailed({ reason })
const lastLine = (text: string): string => text.trim().split("\n").at(-1)?.trim().slice(0, 300) ?? ""

/** The account a task's images come from: a config of its project's or profile's, or the host's own CLI (null). */
type Account = AgentConfigRow | null

export interface GeneratedFile {
  readonly bytes: Uint8Array
  readonly extension: string
}

/** An image staged in the turn's working directory to be edited (HE-153). */
export interface SourceImage {
  readonly bytes: Uint8Array
  readonly extension: "png" | "jpg" | "webp" | "gif"
}

export interface ImageModelShape {
  /**
   * Whether `task` can have images made by at least one generator (Antigravity or GPT Image via Codex).
   * The agent it runs on doesn't matter.
   */
  readonly available: (task: Task) => Effect.Effect<boolean>
  /** Available generators for `task`, ordered with the host's default first. */
  readonly generators: (task: Task) => Effect.Effect<ReadonlyArray<ImageGenerator>>
  /** Whether any task here might: what decides if runs get the server at all. */
  readonly installed: Effect.Effect<boolean>
  readonly generate: (task: Task, prompt: string, aspect: AspectRatio | null, generator?: ImageGenerator | null) => Effect.Effect<GeneratedFile, ImageFailed>
  readonly edit: (
    task: Task,
    source: SourceImage,
    prompt: string,
    aspect: AspectRatio | null,
    generator?: ImageGenerator | null,
  ) => Effect.Effect<GeneratedFile, ImageFailed>
}

export class ImageModel extends Context.Service<ImageModel, ImageModelShape>()("huntaway-server/images/ImageModel") {
  static readonly layer = Layer.effect(
    ImageModel,
    Effect.gen(function* () {
      const config = yield* ServerConfig
      const proc = yield* Proc
      const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
      const fs = yield* FileSystem.FileSystem
      const configs = yield* AgentConfigRepo
      const tasks = yield* TaskRepo
      const hostSettings = yield* HostSettings
      const slots = yield* Semaphore.make(AT_ONCE)

      const runsAntigravity = config.exe !== null && !config.noAgents
      const hostHasAgy = onPath(fs, config.path, config.antigravityBin)
      const hostHasCodex = onPath(fs, config.path, config.codexBin)

      /** The configs belonging to `task`'s project or profile. */
      const taskConfigs = Effect.fnUntraced(function* (task: Task) {
        const project = task.project_id === null ? null : yield* tasks.project(task.project_id)
        const ids = yield* tasks.configs(task.profile_id, project)
        const rows: Array<AgentConfigRow> = []
        for (const id of ids) {
          const row = Option.getOrNull(yield* configs.get(id))
          if (row !== null) rows.push(row)
        }
        return rows
      })

      /** The task's Antigravity account; none when neither it nor the host has one. */
      const antigravityAccountOf = Effect.fnUntraced(function* (rows: ReadonlyArray<AgentConfigRow>) {
        if (!runsAntigravity) return Option.none<Account>()
        const found = rows.find(isAntigravity)
        if (found !== undefined) return Option.some<Account>(found)
        return (yield* hostHasAgy) ? Option.some<Account>(null) : Option.none<Account>()
      })

      /** The task's Codex account; none when the host has no Codex CLI or agents are disabled. */
      const codexAccountOf = Effect.fnUntraced(function* (rows: ReadonlyArray<AgentConfigRow>) {
        if (config.noAgents || !(yield* hostHasCodex)) return Option.none<Account>()
        const found = rows.find((row) => row.agent === "codex")
        return Option.some<Account>(found ?? null)
      })

      /** Available accounts for `task` across both backends. */
      const accountsOf = Effect.fnUntraced(function* (task: Task) {
        const rows = yield* taskConfigs(task)
        const [antigravity, gptImage] = yield* Effect.all([antigravityAccountOf(rows), codexAccountOf(rows)], { concurrency: 2 })
        const available = new Set<ImageGenerator>()
        if (Option.isSome(antigravity)) available.add("antigravity")
        if (Option.isSome(gptImage)) available.add("gpt_image")
        return { antigravity, gptImage, available }
      })

      /** One turn of Antigravity: what it printed. With `source`, the image is staged in the turn's temp dir first. */
      const askAntigravity = Effect.fnUntraced(function* (
        exe: string,
        account: Account,
        prompt: string,
        aspect: AspectRatio | null,
        source: SourceImage | null,
      ) {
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

      const runAntigravity = Effect.fn("ImageModel.antigravity")(function* (
        row: Account,
        prompt: string,
        aspect: AspectRatio | null,
        source: SourceImage | null,
      ) {
        if (config.exe === null || config.noAgents) return yield* failed("This host has no Antigravity CLI (agy) to generate images with.")
        const out = yield* Effect.scoped(askAntigravity(config.exe, row, prompt, aspect, source)).pipe(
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

      /** One ephemeral turn of `codex app-server` with `features.image_generation` enabled and every other tool off. */
      const askCodex = Effect.fnUntraced(function* (account: Account, prompt: string, aspect: AspectRatio | null, source: SourceImage | null) {
        const dir = yield* fs.makeTempDirectoryScoped({ directory: config.tmpDir, prefix: "huntaway-image-" })
        let input: ReadonlyArray<Record<string, unknown>>
        if (source === null) {
          input = [{ type: "text", text: codexImagePrompt(prompt, aspect), text_elements: [] }]
        } else {
          const sourcePath = `${dir}/source.${source.extension}`
          yield* fs.writeFile(sourcePath, source.bytes)
          input = [
            { type: "localImage", path: sourcePath },
            { type: "text", text: codexEditPrompt(sourcePath, prompt, aspect), text_elements: [] },
          ]
        }
        const server = yield* appServer({
          program: config.codexBin,
          cwd: dir,
          env: { ...config.agentEnv, ...(account === null ? {} : { CODEX_HOME: configDir(account, config.home) }) },
          stderr: "ignore",
        }).pipe(Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, spawner))
        yield* server.initialize(config.version || VERSION)
        const acct = yield* server.request("account/read", {}).pipe(Effect.option)
        if (Option.isSome(acct) && isCodexSignedOut(acct.value)) {
          return yield* failed("Codex isn't signed in. Run `codex login` on the board's host (or sign in to your Codex config).")
        }
        const caps = yield* server.request("modelProvider/capabilities/read", {}).pipe(Effect.option)
        if (Option.isSome(caps) && field(caps.value, "imageGeneration") === false) {
          return yield* failed("This Codex account doesn't support image generation.")
        }
        const read = yield* server.request("config/read", { includeLayers: false, cwd: dir }).pipe(Effect.orElseSucceed(() => null))
        const started = yield* server.request("thread/start", {
          cwd: dir,
          ephemeral: true,
          approvalPolicy: "never",
          sandbox: "read-only",
          baseInstructions: CODEX_BASE_INSTRUCTIONS,
          developerInstructions: "",
          config: {
            mcp_servers: disabledMcpServers(read),
            project_doc_max_bytes: 0,
            web_search: "disabled",
            "features.image_generation": true,
            "features.shell_tool": false,
            "features.apply_patch_freeform": false,
            "features.multi_agent": false,
            "features.apps": false,
          },
        })
        const thread = strField(field(started, "thread"), "id")
        if (thread === null) return yield* failed("Codex didn't return a thread id.")
        yield* server.request("turn/start", { threadId: thread, effort: "low", input })
        const items: Array<CodexImageItem> = []
        const said: Array<string> = []
        let turnError: string | null = null
        while (true) {
          const msg = yield* server.next
          if (msg === null) return yield* failed("Codex exited before finishing the image.")
          if ("id" in msg) {
            yield* server.respondError(msg["id"], "Tools and approvals are unavailable while generating an image.")
            continue
          }
          const p = msg["params"]
          const msgThread = strField(p, "threadId")
          if (msgThread !== null && msgThread !== thread) continue
          const method = msg["method"]
          if (method === "item/completed") {
            const item = field(p, "item")
            const img = parseCodexImageItem(item)
            if (img !== null) items.push(img)
            else if (strField(item, "type") === "agentMessage") said.push(strField(item, "text") ?? "")
          } else if (method === "turn/completed") {
            const turn = field(p, "turn")
            if (strField(turn, "status") !== "completed") turnError = strField(field(turn, "error"), "message") ?? "its turn didn't finish"
            break
          }
        }
        return { items, reply: said.join("\n").trim(), error: turnError }
      })

      const runCodex = Effect.fn("ImageModel.codex")(function* (account: Account, prompt: string, aspect: AspectRatio | null, source: SourceImage | null) {
        const out = yield* Effect.scoped(askCodex(account, prompt, aspect, source)).pipe(
          Effect.timeoutOrElse({
            duration: TIMEOUT,
            orElse: () => Effect.fail(failed("Codex timed out while generating the image.")),
          }),
          Effect.mapError((e) => (e._tag === "ImageFailed" ? e : failed(`Codex couldn't be asked: ${e._tag === "AppServerError" ? errorText(e) : e.message}`))),
        )
        const picked = pickCodexImage(out.items)
        if (out.error !== null && picked === null) return yield* failed(`Codex failed: ${out.error}`)
        if (picked === null) return yield* failed(`Codex made no image. It said: ${out.reply.slice(0, 500) || "(nothing)"}`)
        if (picked.result === null && picked.savedPath === null) {
          return yield* failed(`Codex failed: ${picked.failure ?? out.error ?? `image generation ended with ${picked.status ?? "no result"}`}`)
        }
        let bytes: Uint8Array
        if (picked.result !== null) {
          if (picked.result.length > MAX_BASE64) return yield* failed(`The image is larger than ${MAX_BYTES / 1024 / 1024} MB.`)
          bytes = yield* Effect.fromResult(Base64.decode(picked.result)).pipe(Effect.mapError(() => failed("Codex returned invalid image data.")))
          if (bytes.length > MAX_BYTES) return yield* failed(`The image is larger than ${MAX_BYTES / 1024 / 1024} MB.`)
        } else {
          const savedPath = picked.savedPath ?? ""
          const info = yield* fs.stat(savedPath).pipe(Effect.mapError((e) => failed(`The image couldn't be read: ${e.message}`)))
          if (Number(info.size) > MAX_BYTES) return yield* failed(`The image is larger than ${MAX_BYTES / 1024 / 1024} MB.`)
          bytes = yield* fs.readFile(savedPath).pipe(Effect.mapError((e) => failed(`The image couldn't be read: ${e.message}`)))
        }
        const extension = imageExtension(bytes)
        if (extension === null) return yield* failed("What Codex generated isn't an image.")
        return { bytes, extension }
      })

      const run = Effect.fn("ImageModel.run")(function* (
        task: Task,
        prompt: string,
        aspect: AspectRatio | null,
        source: SourceImage | null,
        requested: ImageGenerator | null,
      ) {
        const [{ antigravity, gptImage, available }, settings] = yield* Effect.all([accountsOf(task), hostSettings.get], { concurrency: 2 })
        const chosen = pickGenerator(requested, settings.image_generator ?? null, available)
        if (chosen === null) {
          if (requested === "antigravity") return yield* failed("This host has no Antigravity CLI (agy) to generate images with.")
          if (requested === "gpt_image") return yield* failed("This host has no Codex CLI (codex) to generate images with GPT Image.")
          return yield* failed("This host has neither an Antigravity CLI (agy) nor a Codex CLI (codex) to generate images with.")
        }
        if (chosen === "gpt_image" && Option.isSome(gptImage)) return yield* runCodex(gptImage.value, prompt, aspect, source)
        if (Option.isSome(antigravity)) return yield* runAntigravity(antigravity.value, prompt, aspect, source)
        return yield* failed("This host has no image generator available.")
      })

      const generators = Effect.fnUntraced(function* (task: Task) {
        const [{ available }, settings] = yield* Effect.all([accountsOf(task), hostSettings.get], { concurrency: 2 })
        return orderedGenerators(settings.image_generator ?? null, available)
      })

      const installed = config.noAgents
        ? Effect.succeed(false)
        : Effect.gen(function* () {
            if (yield* hostHasCodex) return true
            if (!runsAntigravity) return false
            if (yield* hostHasAgy) return true
            return (yield* configs.list).some(isAntigravity)
          })

      return ImageModel.of({
        available: (task) => Effect.map(accountsOf(task), ({ available }) => available.size > 0),
        generators,
        installed,
        generate: (task, prompt, aspect, generator = null) => Semaphore.withPermits(slots, 1)(run(task, prompt, aspect, null, generator)),
        edit: (task, source, prompt, aspect, generator = null) => Semaphore.withPermits(slots, 1)(run(task, prompt, aspect, source, generator)),
      })
    }),
  )
}
