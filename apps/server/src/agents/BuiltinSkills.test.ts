import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Result } from "effect"
import { tempDir } from "@huntaway/testing"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { discover } from "./agentTools/files.ts"
import { checkSkill } from "./agentTools/validation.ts"
import { builtinId, BuiltinSkills, checkoutDir, isBuiltinId, LEARNING_SKILLS } from "./BuiltinSkills.ts"
import { writeFile } from "./tests/helpers.ts"

const reading = (skillsDir: string | null) =>
  Effect.flatMap(tempDir, (dataDir) =>
    Effect.provide(Effect.service(BuiltinSkills), BuiltinSkills.layer.pipe(Layer.provide(ServerConfig.layerTest({ dataDir, skillsDir })))),
  )

describe("BuiltinSkills", () => {
  it.effect("validates checkout skills, loads them read-only with folders, and supports release/missing folders", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const { found, notes } = yield* discover(fs, checkoutDir)
      assert.deepStrictEqual([notes, found.map((f) => f.name)], [[], [...LEARNING_SKILLS]])
      for (const f of found) {
        const checked = checkSkill(f.content)
        assert.isTrue(Result.isSuccess(checked), f.name)
        if (Result.isSuccess(checked)) assert.isAbove(checked.success.description.length, 100, f.name)
      }

      const builtins = yield* reading(null)
      assert.strictEqual(builtins.dir, checkoutDir)
      assert.deepStrictEqual(
        builtins.skills.map((s) => [s.id, s.name, s.builtin, s.project_id, s.source_id, s.enabled]),
        LEARNING_SKILLS.map((n) => [builtinId(n), n, true, null, null, true]),
      )
      assert.isTrue(builtins.skills.every((s) => isBuiltinId(s.id) && s.description !== "" && s.updated_at !== ""))
      const guide = builtins.skills.find((s) => s.name === "learning-guide")
      assert.isTrue((yield* fs.exists(`${guide?.dir ?? ""}/checklist.md`)) && (yield* fs.exists(`${guide?.dir ?? ""}/template`)))

      const release = yield* tempDir
      yield* writeFile(`${release}/skills/only/SKILL.md`, "---\nname: only\ndescription: The one.\n---\n")
      assert.deepStrictEqual([(yield* reading(`${release}/skills`)).skills.map((s) => s.name), (yield* reading(`${release}/none`)).skills], [["only"], []])
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})
