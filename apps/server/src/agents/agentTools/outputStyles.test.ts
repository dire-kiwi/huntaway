import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import { writeFile } from "../tests/helpers.ts"
import { BUILT_IN_STYLES, fileStyles, launchStyle, outputStyles, reportedStyles, styleNamed, styleOf } from "./outputStyles.ts"

const task = (output_style: string | null, kind: "task" | "review" = "task") => ({ kind, output_style })

describe("output styles", () => {
  it.effect("resolves precedence, reported styles, menus, matching, and folder overrides (HE-111)", () =>
    Effect.gen(function* () {
      const project = { output_style: "Explanatory" }
      const profile = { default_output_style: "Concise" }
      assert.deepStrictEqual(styleOf(task("Learning"), project, profile), { style: "Learning", from: "task" })
      assert.deepStrictEqual(styleOf(task(null), project, profile), { style: "Explanatory", from: "project" })
      assert.deepStrictEqual(styleOf(task(" "), { output_style: null }, profile), { style: "Concise", from: "profile" })
      assert.deepStrictEqual(
        [
          launchStyle(task(null), null, { default_output_style: "" }),
          launchStyle(task(null, "review"), project, profile),
          launchStyle(task("default", "review"), project, profile),
        ],
        [null, null, "default"],
      )

      assert.deepStrictEqual(reportedStyles({ output_style: "Explanatory", available_output_styles: ["default", "Explanatory", 3, ""] }), {
        current: "Explanatory",
        available: ["default", "Explanatory"],
      })
      assert.deepStrictEqual([reportedStyles({ commands: [] }), reportedStyles(null)], [null, null])

      const files = [{ name: "Terse", description: "Short answers" }]
      assert.deepStrictEqual(outputStyles({ current: "default", available: ["default", "Terse", "plugin:Pirate"] }, files), [
        { name: "default", description: "Claude Code's own: completes coding tasks efficiently" },
        { name: "Terse", description: "Short answers" },
        { name: "plugin:Pirate", description: "" },
      ])
      assert.deepStrictEqual(
        outputStyles(null, files).map((s) => s.name),
        [...BUILT_IN_STYLES.map((s) => s.name), "Terse"],
      )
      assert.strictEqual(outputStyles(null, [{ name: "Learning", description: "Mine" }]).find((s) => s.name === "Learning")?.description, "Mine")

      const styles = [
        { name: "Explanatory", description: "" },
        { name: "explanatory", description: "" },
        { name: "Terse", description: "" },
      ]
      assert.deepStrictEqual([styleNamed(styles, "explanatory"), styleNamed(styles, "TERSE"), styleNamed(styles, "Nope")], ["explanatory", "Terse", null])

      const fs = yield* FileSystem.FileSystem
      const root = yield* fs.makeTempDirectoryScoped()
      yield* writeFile(`${root}/user/terse.md`, "---\nname: Terse\ndescription: Short answers\n---\nBe brief.\n")
      yield* writeFile(`${root}/user/plain.md`, "Write plainly.\n")
      yield* writeFile(`${root}/user/notes.txt`, "not a style")
      yield* writeFile(`${root}/project/terse.md`, "---\nname: Terse\ndescription: The project's\n---\nBe briefer.\n")
      assert.deepStrictEqual(yield* fileStyles(fs, [`${root}/user`, `${root}/project`, `${root}/missing`]), [
        { name: "plain", description: "" },
        { name: "Terse", description: "The project's" },
      ])
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})
