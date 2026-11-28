import { Context, Effect, FileSystem, Layer, Option } from "effect"
import { SkillId } from "@huntaway/contracts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import type { SkillRow } from "./agentTools/effective.ts"
import { discover } from "./agentTools/files.ts"
import { frontmatter } from "./agentTools/validation.ts"

// The skills the board ships (HE-129, docs/plan/16-learning.md "Built-in skills"): the folders of the repository's
// `skills/`, packaged with a release beside its launcher (`scripts/package-server.sh`) and read from the checkout when
// the server runs from one. They are global skills that aren't in the database: listed in Settings → Skills and MCP as
// built in, read-only, switched per profile and per project by their ids (`builtin:<name>`) as any global skill is, and
// off unless switched on. A global skill of the user's with the same name takes the place of one (`AgentTools`'
// `globalSkills`). Every learning thread has `LEARNING_SKILLS` whatever the switches say. Read once, at the start.

/** This checkout's built-in skills: the repository's `skills/` (from `apps/server/src/agents/`). */
const checkoutSkills = new URL("../../../../skills/", import.meta.url)

/** This checkout's built-in skills' folder. */
export const checkoutDir: string = decodeURIComponent(checkoutSkills.pathname).replace(/\/$/, "")

/** The built-in skills every learning thread has, whatever the switches say: the board's extra skills for it. */
export const LEARNING_SKILLS: ReadonlyArray<string> = ["learning-guide", "learning-quiz"]

const PREFIX = "builtin:"

/** A built-in skill's id: its name, so a profile's switch for it means the same on every host. */
export const builtinId = (name: string): SkillId => SkillId.make(`${PREFIX}${name}`)

/** Whether an id is a built-in skill's (no skill the database has is: those are UUIDs). */
export const isBuiltinId = (id: string): boolean => id.startsWith(PREFIX)

export interface BuiltinSkillsShape {
  /** The folder they're read from. */
  readonly dir: string
  /** Each with its folder (`dir`), which a run's skills folder copies whole. */
  readonly skills: ReadonlyArray<SkillRow>
}

export class BuiltinSkills extends Context.Service<BuiltinSkills, BuiltinSkillsShape>()("huntaway-server/agents/BuiltinSkills") {
  static readonly layer = Layer.effect(
    BuiltinSkills,
    Effect.gen(function* () {
      const config = yield* ServerConfig
      const fs = yield* FileSystem.FileSystem
      const dir = config.skillsDir ?? checkoutDir
      const none: BuiltinSkillsShape = { dir, skills: [] }
      if (!(yield* fs.exists(dir).pipe(Effect.orElseSucceed(() => false)))) {
        // Tests give a folder that isn't there for none.
        if (config.skillsDir === null || config.release) yield* Effect.logWarning(`no built-in skills in ${dir}: learning threads go without theirs`)
        return none
      }
      // With no subfolder given, `discover` doesn't fail.
      const { found, notes } = yield* discover(fs, dir).pipe(Effect.orElseSucceed(() => ({ found: [], notes: [] })))
      for (const note of notes) yield* Effect.logWarning(`a built-in skill left out: ${note}`)
      const skills = yield* Effect.forEach(
        found,
        (f) =>
          Effect.gen(function* () {
            const folder = f.path === "" ? dir : `${dir}/${f.path}`
            const info = yield* fs.stat(`${folder}/SKILL.md`).pipe(Effect.option)
            const at = Option.match(
              Option.flatMap(info, (i) => i.mtime),
              { onNone: () => "", onSome: (d) => d.toISOString() },
            )
            const row: SkillRow = {
              id: builtinId(f.name),
              project_id: null,
              name: f.name,
              description: frontmatter(f.content)?.description ?? "",
              content: f.content,
              enabled: true,
              source_id: null,
              source_path: null,
              builtin: true,
              dir: folder,
              created_at: at,
              updated_at: at,
            }
            return row
          }),
        { concurrency: 1 },
      )
      return { dir, skills }
    }),
  )
}
