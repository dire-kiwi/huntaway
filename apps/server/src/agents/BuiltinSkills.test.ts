import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Result } from "effect"
import { tempDir } from "@huntaway/testing"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { discover } from "./agentTools/files.ts"
import { checkSkill } from "./agentTools/validation.ts"
import { builtinId, BuiltinSkills, checkoutDir, isBuiltinId, LEARNING_SKILLS } from "./BuiltinSkills.ts"

// The skills the board ships (HE-129): the repository's `skills/`, as the board's own checks take a skill, and read
// whole from the checkout or from a release's folder.

const reading = (skillsDir: string | null) =>
  Effect.gen(function* () {
    const dataDir = yield* tempDir
    const layer = BuiltinSkills.layer.pipe(Layer.provide(ServerConfig.layerTest({ dataDir, skillsDir })))
    return yield* Effect.provide(Effect.service(BuiltinSkills), layer)
  })

describe("BuiltinSkills", () => {
  it.effect("the checkout's skills pass the board's own validation, as a skill source's would", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const { found, notes } = yield* discover(fs, checkoutDir)
      assert.deepStrictEqual(notes, [])
      assert.deepStrictEqual(
        found.map((f) => f.name),
        [...LEARNING_SKILLS],
      )
      for (const f of found) {
        const checked = checkSkill(f.content)
        assert.isTrue(Result.isSuccess(checked), f.name)
        if (Result.isSuccess(checked)) assert.isAbove(checked.success.description.length, 100, f.name)
      }
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.effect("are read from the checkout, built in and read-only, each with its whole folder", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const builtins = yield* reading(null)
      assert.strictEqual(builtins.dir, checkoutDir)
      assert.deepStrictEqual(
        builtins.skills.map((s) => [s.id, s.name, s.builtin, s.project_id, s.source_id, s.enabled]),
        LEARNING_SKILLS.map((n) => [builtinId(n), n, true, null, null, true]),
      )
      assert.isTrue(builtins.skills.every((s) => isBuiltinId(s.id) && s.description !== "" && s.updated_at !== ""))
      const guide = builtins.skills.find((s) => s.name === "learning-guide")
      // The guide's checklist and template go with it.
      assert.isTrue(yield* fs.exists(`${guide?.dir ?? ""}/checklist.md`))
      assert.isTrue(yield* fs.exists(`${guide?.dir ?? ""}/template`))
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.effect("are read from the folder given (a release's), and none from a folder that isn't there", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const release = yield* tempDir
      yield* fs.makeDirectory(`${release}/skills/only`, { recursive: true })
      yield* fs.writeFileString(`${release}/skills/only/SKILL.md`, "---\nname: only\ndescription: The one.\n---\n")
      assert.deepStrictEqual(
        (yield* reading(`${release}/skills`)).skills.map((s) => s.name),
        ["only"],
      )
      assert.deepStrictEqual((yield* reading(`${release}/none`)).skills, [])
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})
