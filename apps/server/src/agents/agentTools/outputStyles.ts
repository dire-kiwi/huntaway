import { Effect } from "effect"
import type { FileSystem } from "effect"
import type { Profile, Project, Task, TaskSkill } from "@huntaway/contracts"
import { BUILT_IN_OUTPUT_STYLES } from "@huntaway/shared"
import { isRecord } from "../adapterSupport.ts"
import { frontmatter } from "./validation.ts"

export const BUILT_IN_STYLES: ReadonlyArray<TaskSkill> = BUILT_IN_OUTPUT_STYLES

export interface ReportedStyles {
  readonly current: string | null
  readonly available: ReadonlyArray<string>
}

export const reportedStyles = (response: unknown): ReportedStyles | null => {
  if (!isRecord(response) || !Array.isArray(response["available_output_styles"])) return null
  return {
    current: typeof response["output_style"] === "string" ? response["output_style"] : null,
    available: response["available_output_styles"].filter((s): s is string => typeof s === "string" && s !== ""),
  }
}

export const fileStyles = (fs: FileSystem.FileSystem, dirs: ReadonlyArray<string>): Effect.Effect<ReadonlyArray<TaskSkill>> =>
  Effect.gen(function* () {
    const out = new Map<string, TaskSkill>()
    for (const dir of dirs) {
      const names = yield* fs.readDirectory(dir).pipe(Effect.orElseSucceed((): Array<string> => []))
      for (const file of names.toSorted()) {
        if (!file.endsWith(".md") || file.startsWith(".")) continue
        const text = yield* fs.readFileString(`${dir}/${file}`).pipe(Effect.orElseSucceed(() => null))
        if (text === null) continue
        const f = frontmatter(text)
        const name = f !== null && f.name !== "" ? f.name : file.slice(0, -3)
        out.delete(name)
        out.set(name, { name, description: f?.description ?? "" })
      }
    }
    return [...out.values()]
  })

export const outputStyles = (reported: ReportedStyles | null, files: ReadonlyArray<TaskSkill>): ReadonlyArray<TaskSkill> => {
  const known = [...BUILT_IN_STYLES, ...files]
  const described = (name: string): TaskSkill => known.findLast((s) => s.name === name) ?? { name, description: "" }
  const names = reported !== null && reported.available.length > 0 ? reported.available : known.map((s) => s.name)
  return [...new Set(names)].map(described)
}

export const styleNamed = (styles: ReadonlyArray<TaskSkill>, name: string): string | null =>
  styles.find((s) => s.name === name)?.name ?? styles.find((s) => s.name.toLowerCase() === name.toLowerCase())?.name ?? null

const named = (s: string | null | undefined): string | null => (s != null && s.trim() !== "" ? s.trim() : null)

export const styleOf = (
  task: Pick<Task, "kind" | "output_style">,
  project: Pick<Project, "output_style"> | null,
  profile: Pick<Profile, "default_output_style"> | null,
): { readonly style: string; readonly from: "task" | "project" | "profile" } | null => {
  const own = named(task.output_style)
  if (own !== null) return { style: own, from: "task" }
  if (task.kind === "review") return null
  const ofProject = named(project?.output_style)
  if (ofProject !== null) return { style: ofProject, from: "project" }
  const ofProfile = named(profile?.default_output_style)
  return ofProfile === null ? null : { style: ofProfile, from: "profile" }
}

export const launchStyle = (...args: Parameters<typeof styleOf>): string | null => styleOf(...args)?.style ?? null
