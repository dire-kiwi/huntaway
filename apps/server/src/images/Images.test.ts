import { assert, describe, it } from "@effect/vitest"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { Effect, FileSystem, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { AttachmentId, CallId, ProjectId } from "@huntaway/contracts"
import { generatedImage } from "@huntaway/shared"
import { fakeAgent, tempDir, TestBoard } from "@huntaway/testing"
import { callResult } from "../mcp/jsonrpc.ts"
import { McpServers } from "../mcp/McpServers.ts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { setTask, task } from "../mcp/tools/tests/board.ts"
import { caller, since } from "../mcp/tools/tests/calls.ts"
import type { Caller } from "../mcp/tools/tests/calls.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { Attachments } from "../tasks/Attachments.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { Images } from "./Images.ts"

type AgyHow = "image" | "nothing" | "signed-out" | "text-file"
type CodexHow = "image" | "saved-path" | "nothing" | "signed-out" | "no-capability" | "usage-limit" | "text-file"
type BoardOpts = { readonly agy?: AgyHow | false; readonly agyCli?: boolean; readonly codex?: CodexHow | false }
type BoardEnv = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope

const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const launcher = (dir: string, how: AgyHow) => `#!/bin/sh
turn_dir=$(dirname "$2"); staged=
for f in "$turn_dir"/source.*; do [ -f "$f" ] && staged="$(basename "$f"):$(wc -c < "$f" | tr -d ' ')"; done
{ echo "home=$GEMINI_HOME"; echo "staged=$staged"; cat "$2"; echo; cat; echo; } >> ${dir}/seen
${how === "signed-out" ? "exit 3" : ""}
brain=${dir}/.gemini/antigravity-cli/brain/s-1; mkdir -p "$brain"
${how === "image" ? `printf '\\377\\330\\377\\340jpeg' > "$brain/barn_1.jpg"` : how === "text-file" ? `echo "not an image" > "$brain/barn_1.jpg"` : ""}
echo '{"method":"thread/started","params":{"thread":{"id":"s-1"}}}'
echo '{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"I would rather not."}}}'
echo '{"method":"turn/completed","params":{"turn":{"id":"t","status":"completed"}}}'
`

const fakeCodex = (dir: string, how: CodexHow = "image") => `#!/usr/bin/env node
const readline = require("node:readline"), fs = require("node:fs"), path = require("node:path");
const logPath = "${dir}/codex-seen.jsonl", how = "${how}";
const send = (m) => process.stdout.write(JSON.stringify(m) + "\\n");
const png = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d]);
const record = (e) => fs.appendFileSync(logPath, JSON.stringify({ codexHome: process.env.CODEX_HOME ?? "", ...e }) + "\\n");
const item = (it) => send({ method: "item/completed", params: { threadId: "codex-th-1", item: it } });
readline.createInterface({ input: process.stdin }).on("line", (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line); record({ method: msg.method, params: msg.params });
  if (msg.method === "initialize") return send({ id: msg.id, result: { userAgent: "fake-codex" } });
  if (msg.method === "initialized") return;
  if (msg.method === "account/read") return send({ id: msg.id, result: { account: how === "signed-out" ? null : { type: "chatgpt" }, requiresOpenaiAuth: true } });
  if (msg.method === "modelProvider/capabilities/read") return send({ id: msg.id, result: { imageGeneration: how !== "no-capability", webSearch: true } });
  if (msg.method === "config/read") return send({ id: msg.id, result: { config: { mcp_servers: { extra: { command: "x" } } } } });
  if (msg.method === "thread/start") return send({ id: msg.id, result: { thread: { id: "codex-th-1" }, model: "gpt-test" } });
  if (msg.method !== "turn/start") return;
  const localImg = (Array.isArray(msg.params?.input) ? msg.params.input : []).find((p) => p && p.type === "localImage");
  if (localImg && typeof localImg.path === "string" && fs.existsSync(localImg.path)) record({ staged: path.basename(localImg.path) + ":" + fs.statSync(localImg.path).size });
  send({ id: msg.id, result: { turn: { id: "turn-1" } } });
  if (how === "image") item({ type: "imageGeneration", id: "ig-1", status: "completed", result: png.toString("base64"), failure: null });
  else if (how === "saved-path") { const saved = path.join("${dir}", "codex-saved.png"); fs.writeFileSync(saved, png); item({ type: "imageGeneration", id: "ig-1", status: "completed", fileId: "f-1", savedPath: saved, failure: null }); }
  else if (how === "text-file") item({ type: "imageGeneration", id: "ig-1", status: "completed", result: Buffer.from("not an image").toString("base64"), failure: null });
  else if (how === "usage-limit") item({ type: "imageGeneration", id: "ig-1", status: "failed", result: "", failure: { type: "usageLimitExceeded", limitId: "img", resetsAt: null } });
  else if (how === "nothing") item({ type: "agentMessage", text: "I cannot draw that." });
  send({ method: "turn/completed", params: { threadId: "codex-th-1", turn: { id: "turn-1", status: "completed" } } });
});
`

const test = <A, E>(name: string, body: (dir: string) => Effect.Effect<A, E, BoardEnv>, { agy = "image", agyCli = true, codex = false }: BoardOpts = {}) =>
  it.live(name, () =>
    Effect.gen(function* () {
      const [fs, dir] = [yield* FileSystem.FileSystem, yield* tempDir]
      if (agy !== false) {
        yield* fs.writeFileString(`${dir}/huntaway`, launcher(dir, agy))
        yield* fs.chmod(`${dir}/huntaway`, 0o755)
        if (agyCli) yield* fs.writeFileString(`${dir}/agy`, "")
      }
      if (codex !== false) {
        yield* fs.writeFileString(`${dir}/codex`, fakeCodex(dir, codex))
        yield* fs.chmod(`${dir}/codex`, 0o755)
      }
      const cfg = {
        home: dir,
        ...(agy !== false ? { exe: `${dir}/huntaway`, antigravityBin: `${dir}/agy` } : {}),
        ...(codex !== false ? { codexBin: `${dir}/codex` } : {}),
      }
      return yield* body(dir).pipe(Effect.scoped, Effect.provide(TestBoard(cfg)))
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

const Said = Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) })
const InitAnswer = Schema.Struct({ result: Schema.Struct({ instructions: Schema.String }) })
const TextPart = Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })
const ImagePart = Schema.Struct({ type: Schema.Literal("image"), mimeType: Schema.String, data: Schema.String })
const PNG = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d])
const BARN = { title: "Red barn!", prompt: "a red barn at dusk" }
const TOOLS = [{ name: "images", preApproved: true, tools: ["generate_image", "edit_image", "list_images", "get_image", "attach_image"] }]
const hasAll = (s: string, parts: ReadonlyArray<string>) => {
  for (const p of parts) assert.include(s, p)
}
const serverInstructions = (c: Pick<Caller, "agent">) =>
  Effect.flatMap(McpServers, (s) => s.answer("images", "thread", { id: 1, method: "initialize", params: {} }, null, c.agent.run.id)).pipe(
    Effect.map((a) => (Schema.is(InitAnswer)(a) ? a.result.instructions : assert.fail("no initialize instructions"))),
  )
const call = (c: Pick<Caller, "agent">, tool: string, args: unknown) =>
  Effect.gen(function* () {
    const id = CallId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const result = yield* callResult(yield* (yield* ToolCalls).call({ call_id: id, run: c.agent.run.id, server: "images", tool, args }), "images")
    if (!Schema.is(Said)(result)) return assert.fail("not a tool's result")
    const text = result.content
      .filter(Schema.is(TextPart))
      .map((p) => p.text)
      .join("\n")
    return { text, error: result.isError === true, images: result.content.filter(Schema.is(ImagePart)).map((p) => p.mimeType) }
  })
const okCall = (c: Pick<Caller, "agent">, tool: string, args: unknown) =>
  Effect.map(call(c, tool, args), (s) => {
    assert.isFalse(s.error, s.text)
    return s
  })
const expectErr = (c: Pick<Caller, "agent">, tool: string, args: unknown, includes?: string) =>
  Effect.map(call(c, tool, args), (s) => {
    assert.isTrue(s.error)
    if (includes !== undefined) assert.include(s.text, includes)
  })
const made = (c: Pick<Caller, "agent">, args: object = {}) =>
  Effect.map(okCall(c, "generate_image", { ...BARN, ...args }), (s) => AttachmentId.make(generatedImage(s.text)?.id ?? assert.fail(`no image in: ${s.text}`)))
const projectOf = (c: Caller) =>
  Effect.map(
    Effect.flatMap(TaskRepo, (r) => r.get(c.task)),
    (t) => t?.project_id ?? assert.fail("no project"),
  )

describe("images", () => {
  test("generates with host Antigravity, handles drafts/attaching, isolation, and task deletion", (dir) =>
    Effect.gen(function* () {
      const [fs, images, attachments] = [yield* FileSystem.FileSystem, yield* Images, yield* Attachments]
      const c = yield* caller("ivan", "Board")
      const project = yield* projectOf(c)
      const projRow = yield* (yield* Projects).get(project)
      eq(yield* (yield* McpServers).defined, TOOLS)
      assert.include((yield* call(c, "list_images", {})).text, "no images yet")
      const events = yield* since
      const said = yield* okCall(c, "generate_image", { ...BARN, aspect_ratio: "16:9" })
      assert.isTrue(said.images.join() === "image/jpeg" && said.text.includes("attached to your task"))
      const file = generatedImage(said.text) ?? assert.fail(said.text)
      const copy = /A copy you can use: (.*)/.exec(said.text)?.[1] ?? assert.fail(said.text)
      eq([file.name, (yield* fs.readFile(copy)).length], ["red-barn.jpg", 8])
      eq(
        (yield* events.seen).filter((e) => e["type"] === "images"),
        [{ type: "images", project_id: project }],
      )
      const gallery = yield* images.list(project)
      const row = gallery.map((i) => [i.id, i.task_id, i.attached, i.title, i.prompt, i.aspect_ratio, i.name, i.size])
      eq(row, [[file.id, c.task, true, "Red barn!", BARN.prompt, "16:9", "red-barn.jpg", 8]])
      eq(yield* images.ofTask(c.task), gallery)
      hasAll(yield* fs.readFileString(`${dir}/seen`), [
        "home=\n",
        `"program":"${dir}/agy","args":["acp"]`,
        '"input":false',
        '"mcp_servers":[]',
        "Aspect ratio: 16:9.",
        BARN.prompt,
      ])

      const draft = yield* made(c, { attach: false })
      assert.strictEqual((yield* images.ofTask(c.task)).length, 1)
      assert.include((yield* call(c, "list_images", {})).text, "by your task, not attached")
      const second = { agent: yield* fakeAgent({ task: (yield* task(projRow, "another")).id }) }
      assert.include((yield* call(second, "list_images", {})).text, draft)
      eq((yield* call(second, "get_image", { id: draft })).images, ["image/jpeg"])
      assert.include((yield* call(second, "attach_image", { id: draft })).text, "only to the task that generated it")
      assert.include((yield* call(c, "attach_image", { id: draft })).text, "attached to your task")
      assert.strictEqual((yield* images.ofTask(c.task)).length, 2)
      assert.include((yield* call(c, "attach_image", { id: draft, attached: false })).text, "off your task")
      eq([(yield* images.ofTask(c.task)).length, (yield* images.list(project)).length], [1, 2])
      yield* images.remove(draft)

      const stranger = yield* caller("ann", "Other")
      assert.include((yield* call(stranger, "get_image", { id: file.id })).text, "no image")
      assert.include((yield* call(stranger, "attach_image", { id: file.id })).text, "no image")
      yield* expectErr(yield* caller("bob"), "generate_image", BARN)
      yield* setTask(c.task, { kind: "review" })
      yield* expectErr(c, "generate_image", BARN)
      assert.strictEqual((yield* images.list(project)).length, 1)

      const firstId = AttachmentId.make(file.id)
      yield* (yield* SqlClient.SqlClient)`DELETE FROM tasks WHERE id = ${c.task}`
      eq(
        (yield* images.list(project)).map((i) => [i.id, i.task_id]),
        [[firstId, null]],
      )
      assert.isTrue((yield* attachments.referenced).has(firstId))
      yield* images.remove(firstId)
      eq([yield* images.list(project), (yield* attachments.referenced).has(firstId)], [[], false])
      assert.strictEqual((yield* Effect.flip(images.remove(firstId)))._tag, "ImageNotFound")
      eq(yield* images.list(ProjectId.make("none")), [])
    }))

  test(
    "uses the profile's Antigravity account when it has one, without the host's",
    (dir) =>
      Effect.gen(function* () {
        const [c, servers, configs] = [yield* caller("ivan", "Board"), yield* McpServers, yield* AgentConfigs]
        eq(yield* servers.defined, [], "no account, no server")
        assert.include((yield* call(c, "generate_image", BARN)).text, "images")
        const other = yield* configs.create({ name: "other", agent: "acp", command: "my-agent --acp" })
        const agy = yield* configs.create({ name: "agy", agent: "acp", config_dir: `${dir}/work` })
        yield* (yield* Profiles).update(c.profile.id, { claude_config_ids: [other.id, agy.id] })
        assert.strictEqual((yield* servers.defined).length, 1)
        yield* made(c)
        hasAll(yield* (yield* FileSystem.FileSystem).readFileString(`${dir}/seen`), [`home=${dir}/work\n`, '"program":"agy"'])
      }),
    { agyCli: false },
  )

  test("edits gallery/workspace/temp/attachment images and refuses invalid edit_image inputs (HE-153)", (dir) =>
    Effect.gen(function* () {
      const [fs, images] = [yield* FileSystem.FileSystem, yield* Images]
      const c = yield* caller("ivan", "Board")
      const project = yield* projectOf(c)
      const originalId = yield* made(c)
      const events = yield* since
      const edited = yield* okCall(c, "edit_image", { id: originalId, title: "Barn in snow", prompt: "add falling snow to the scene", aspect_ratio: "16:9" })
      const editedFile = generatedImage(edited.text) ?? assert.fail(edited.text)
      assert.notStrictEqual(editedFile.id, originalId)
      eq([edited.images, editedFile.name, (yield* images.list(project)).length], [["image/jpeg"], "barn-in-snow.jpg", 2])
      eq(
        (yield* events.seen).filter((e) => e["type"] === "images"),
        [{ type: "images", project_id: project }],
      )
      hasAll(yield* fs.readFileString(`${dir}/seen`), ["staged=source.jpg:8\n", "source.jpg", "add falling snow to the scene", "Aspect ratio: 16:9."])

      const row = (yield* (yield* TaskRepo).get(c.task)) ?? assert.fail("no task")
      const workspace = row.worktree_path ?? (yield* (yield* Projects).get(project)).repo_path
      yield* fs.makeDirectory(`${workspace}/assets`, { recursive: true })
      yield* fs.writeFile(`${workspace}/assets/logo.png`, PNG)
      const fromRepo = yield* okCall(c, "edit_image", { path: "assets/logo.png", title: "Dark logo", prompt: "invert to dark mode", attach: false })
      const fromRepoFile = generatedImage(fromRepo.text) ?? assert.fail(fromRepo.text)
      eq([(yield* images.list(project)).length, (yield* images.ofTask(c.task)).length], [3, 2])
      assert.isFalse((yield* images.get(AttachmentId.make(fromRepoFile.id))).attached)
      assert.include(yield* fs.readFileString(`${dir}/seen`), "staged=source.png:12\n")

      const tmpDir = (yield* (yield* TaskTmp).ensure(row)) ?? assert.fail("no tmp")
      yield* fs.writeFile(`${tmpDir}/shot.png`, PNG)
      yield* okCall(c, "edit_image", { path: `${tmpDir}/shot.png`, title: "Cleaned shot", prompt: "crop the border" })
      const uploaded = yield* (yield* Attachments).save("pasted.png", PNG)
      yield* setTask(c.task, { description: `Please edit ${uploaded.path}` })
      yield* okCall(c, "edit_image", { path: uploaded.path, title: "Edited paste", prompt: "brighten colours" })
      assert.strictEqual((yield* images.list(project)).length, 5)

      yield* expectErr(c, "edit_image", { title: "X", prompt: "make blue" })
      yield* expectErr(c, "edit_image", { id: originalId, path: "a.png", title: "X", prompt: "make blue" })
      yield* expectErr(yield* caller("ann", "Other"), "edit_image", { id: originalId, title: "X", prompt: "steal" }, "no image")
      const outside = `${dir}/outside.png`
      yield* fs.writeFile(outside, PNG)
      yield* expectErr(c, "edit_image", { path: outside, title: "X", prompt: "edit" }, "must be inside")
      yield* fs.symlink(outside, `${workspace}/escape.png`)
      yield* expectErr(c, "edit_image", { path: "escape.png", title: "X", prompt: "edit" }, "must be inside")
      yield* fs.writeFileString(`${workspace}/notes.txt`, "hello")
      yield* expectErr(c, "edit_image", { path: "notes.txt", title: "X", prompt: "edit" }, "isn't a supported image")
      yield* expectErr(yield* caller("bob"), "edit_image", { id: originalId, title: "X", prompt: "edit" })
      yield* setTask(c.task, { kind: "review" })
      yield* expectErr(c, "edit_image", { id: originalId, title: "X", prompt: "edit" })
    }))

  test(
    "generates and edits images with GPT Image via Codex when only Codex is installed (HE-167)",
    (dir) =>
      Effect.gen(function* () {
        const [fs, c] = [yield* FileSystem.FileSystem, yield* caller("ivan", "Board")]
        const project = yield* projectOf(c)
        eq(yield* (yield* McpServers).defined, TOOLS)
        assert.include(yield* serverInstructions(c), "GPT Image (Codex)")
        const said = yield* okCall(c, "generate_image", { ...BARN, aspect_ratio: "16:9" })
        const file = generatedImage(said.text) ?? assert.fail(said.text)
        eq([said.images, file.name], [["image/png"], "red-barn.png"])
        const edited = yield* okCall(c, "edit_image", { id: AttachmentId.make(file.id), title: "Snowy barn", prompt: "add falling snow", aspect_ratio: "1:1" })
        eq([edited.images, (yield* (yield* Images).list(project)).length], [["image/png"], 2])
        hasAll(yield* fs.readFileString(`${dir}/codex-seen.jsonl`), [
          '"features.image_generation":true',
          '"features.shell_tool":false',
          '"extra":{"enabled":false}',
          "Aspect ratio: 16:9.",
          BARN.prompt,
          '"staged":"source.png:12"',
          '"type":"localImage"',
          "add falling snow",
        ])
        yield* expectErr(c, "generate_image", { ...BARN, generator: "antigravity" }, "Antigravity CLI")
      }),
    { agy: false, codex: "image" },
  )

  test(
    "uses the profile's Codex config CODEX_HOME and supports savedPath fallback (HE-167)",
    (dir) =>
      Effect.gen(function* () {
        const c = yield* caller("ivan", "Board")
        const codexCfg = yield* (yield* AgentConfigs).create({ name: "codex-work", agent: "codex", config_dir: `${dir}/codex-work` })
        yield* (yield* Profiles).update(c.profile.id, { claude_config_ids: [codexCfg.id] })
        eq((yield* okCall(c, "generate_image", BARN)).images, ["image/png"])
        assert.include(yield* (yield* FileSystem.FileSystem).readFileString(`${dir}/codex-seen.jsonl`), `"codexHome":"${dir}/codex-work"`)
      }),
    { agy: false, codex: "saved-path" },
  )

  test(
    "switches between Antigravity and GPT Image via host setting and per-call override (HE-167)",
    (dir) =>
      Effect.gen(function* () {
        const c = yield* caller("ivan", "Board")
        const genMime = (args: object = {}) => Effect.map(okCall(c, "generate_image", { ...BARN, ...args }), (s) => s.images)
        assert.include(yield* serverInstructions(c), 'Antigravity by default, or GPT Image (Codex) (pass `generator: "gpt_image"`)')
        eq([yield* genMime(), yield* genMime({ generator: "gpt_image" })], [["image/jpeg"], ["image/png"]])
        yield* (yield* HostSettings).update({ image_generator: "gpt_image" })
        assert.include(yield* serverInstructions(c), 'GPT Image (Codex) by default, or Antigravity (pass `generator: "antigravity"`)')
        eq([yield* genMime(), yield* genMime({ generator: "antigravity" })], [["image/png"], ["image/jpeg"]])
        const fs = yield* FileSystem.FileSystem
        eq([yield* fs.exists(`${dir}/seen`), yield* fs.exists(`${dir}/codex-seen.jsonl`)], [true, true])
      }),
    { agy: "image", codex: "image" },
  )

  for (const [label, opts, says] of [
    ["antigravity signed-out", { agy: "signed-out" }, "sign in"],
    ["antigravity nothing", { agy: "nothing" }, "made no image. It said: I would rather not."],
    ["antigravity text-file", { agy: "text-file" }, "isn't an image"],
    ["codex signed-out", { agy: false, codex: "signed-out" }, "codex login"],
    ["codex no-capability", { agy: false, codex: "no-capability" }, "doesn't support image generation"],
    ["codex usage-limit", { agy: false, codex: "usage-limit" }, "usage limit exceeded"],
    ["codex nothing", { agy: false, codex: "nothing" }, "made no image. It said: I cannot draw that."],
    ["codex text-file", { agy: false, codex: "text-file" }, "isn't an image"],
  ] as const)
    test(
      `says why there's no image: ${label}`,
      () =>
        Effect.gen(function* () {
          const c = yield* caller("ivan", "Board")
          yield* expectErr(c, "generate_image", BARN, says)
          eq(yield* (yield* Images).list(yield* projectOf(c)), [])
        }),
      opts,
    )
})
