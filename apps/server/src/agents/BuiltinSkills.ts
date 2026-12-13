import { Context, Effect, FileSystem, Layer, Option } from "effect"
import { SkillId } from "@huntaway/contracts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import type { SkillRow } from "./agentTools/effective.ts"
import { discover } from "./agentTools/files.ts"
import { frontmatter } from "./agentTools/validation.ts"

export const checkoutDir: string = decodeURIComponent(new URL("../../../../skills/", import.meta.url).pathname).replace(/\/$/, "")
export const LEARNING_SKILLS: ReadonlyArray<string> = ["learning-guide", "learning-quiz"]

const PREFIX = "builtin:"
export const builtinId = (name: string): SkillId => SkillId.make(`${PREFIX}${name}`)
export const isBuiltinId = (id: string): boolean => id.startsWith(PREFIX)

export class BuiltinSkills extends Context.Service<BuiltinSkills>()("huntaway-server/agents/BuiltinSkills", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const dir = config.skillsDir ?? checkoutDir
    if (!(yield* fs.exists(dir).pipe(Effect.orElseSucceed(() => false)))) {
      if (config.skillsDir === null || config.release) yield* Effect.logWarning(`no built-in skills in ${dir}: learning threads go without theirs`)
      return { dir, skills: [] as ReadonlyArray<SkillRow> }
    }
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
    return { dir, skills: skills }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
