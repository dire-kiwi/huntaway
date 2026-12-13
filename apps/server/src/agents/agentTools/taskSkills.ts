import { Effect, Option, Schema } from "effect"
import type { FileSystem } from "effect"
import type { TaskSkill } from "@huntaway/contracts"
import { frontmatter } from "./validation.ts"

type Fs = FileSystem.FileSystem

interface FoundSkill {
  readonly name: string
  readonly otherName: string | null
  readonly alias: boolean
  readonly description: string
  readonly userInvocable: boolean
}

const subdirs = (fs: Fs, dir: string) =>
  Effect.gen(function* () {
    const names = yield* fs.readDirectory(dir).pipe(Effect.orElseSucceed((): Array<string> => []))
    const out: Array<string> = []
    for (const n of names.toSorted()) {
      const info = yield* fs.stat(`${dir}/${n}`).pipe(Effect.option)
      if (Option.isSome(info) && info.value.type === "Directory") out.push(n)
    }
    return out
  })

const findSkills = (fs: Fs, dir: string, depth: number, prefix: string, out: Array<FoundSkill>): Effect.Effect<void> =>
  Effect.gen(function* () {
    for (const folder of yield* subdirs(fs, dir)) {
      if (folder.startsWith(".") || folder === "node_modules") continue
      const path = `${dir}/${folder}`
      const content = yield* fs.readFileString(`${path}/SKILL.md`).pipe(Effect.option)
      if (Option.isSome(content)) {
        const name = `${prefix}${folder}`
        if (out.some((f) => f.name === name)) continue
        const f = frontmatter(content.value)
        const alias = f !== null && f.name !== "" ? (f.name.startsWith(prefix) ? f.name : `${prefix}${f.name}`) : null
        out.push({
          otherName: alias !== null && alias !== name ? alias : null,
          name,
          alias: false,
          description: f?.description ?? "",
          userInvocable: f?.user_invocable ?? true,
        })
      } else if (depth > 1) yield* findSkills(fs, path, depth - 1, prefix, out)
    }
  })

const addAliases = (found: Array<FoundSkill>): void => {
  const aliases = found.flatMap((f) =>
    f.otherName === null ? [] : [{ name: f.otherName, otherName: null, alias: true, description: f.description, userInvocable: f.userInvocable }],
  )
  for (const a of aliases) if (!found.some((f) => f.name === a.name)) found.push(a)
}

const decodeInstalls = Schema.decodeUnknownOption(
  Schema.fromJsonString(
    Schema.Struct({
      plugins: Schema.optionalKey(
        Schema.Record(
          Schema.String,
          Schema.Array(
            Schema.Struct({
              scope: Schema.optionalKey(Schema.Unknown),
              projectPath: Schema.optionalKey(Schema.Unknown),
              installPath: Schema.optionalKey(Schema.Unknown),
            }),
          ),
        ),
      ),
    }),
  ),
)

export const installedPlugins = (fs: Fs, configDir: string, places: ReadonlyArray<string>) =>
  Effect.gen(function* () {
    const text = yield* fs.readFileString(`${configDir}/plugins/installed_plugins.json`).pipe(Effect.option)
    if (Option.isNone(text)) return []
    const parsed = decodeInstalls(text.value)
    const plugins = Option.isSome(parsed) ? (parsed.value.plugins ?? {}) : {}
    const canonical = (p: string) => fs.realPath(p).pipe(Effect.option)
    const same = (a: string, b: string) =>
      Effect.gen(function* () {
        if (a === b) return true
        const x = yield* canonical(a)
        return Option.isSome(x) && Option.getOrNull(yield* canonical(b)) === x.value
      })
    const out: Array<readonly [string, string]> = []
    for (const id of Object.keys(plugins).toSorted()) {
      const plugin = id.split("@")[0] ?? id
      let best: readonly [number, string] | null = null
      for (const i of plugins[id] ?? []) {
        if (typeof i.installPath !== "string") continue
        let here = false
        if (typeof i.projectPath === "string") for (const d of places) if (!here && (yield* same(i.projectPath, d))) here = true
        const rank = i.scope === "local" ? (here ? 3 : null) : i.scope === "project" ? (here ? 2 : null) : 1
        if (rank !== null && (best === null || rank >= best[0])) best = [rank, i.installPath]
      }
      if (best !== null) out.push([plugin, best[1]])
    }
    return out
  })

export const claudeSkills = (fs: Fs, configDir: string, dirs: ReadonlyArray<string>, repo: string | null, lastRun: ReadonlyArray<string>) =>
  Effect.gen(function* () {
    const user = `${configDir}/skills`
    const own: Array<FoundSkill> = []
    yield* findSkills(fs, user, 1, "", own)
    for (const d of dirs) yield* findSkills(fs, `${d}/.claude/skills`, 1, "", own)
    addAliases(own)
    const plugins: Array<FoundSkill> = []
    for (const [plugin, path] of yield* installedPlugins(fs, configDir, [...dirs, ...(repo === null ? [] : [repo])])) {
      const found: Array<FoundSkill> = []
      yield* findSkills(fs, `${path}/skills`, 1, `${plugin}:`, found)
      addAliases(found)
      plugins.push(...found)
    }
    const synced: Array<FoundSkill> = []
    yield* findSkills(fs, `${user}/synced`, 2, "", synced)
    const exact = (n: string) => own.find((f) => f.name === n) ?? plugins.find((f) => f.name === n)
    const describe = (n: string) => {
      const colon = n.lastIndexOf(":")
      const short = colon >= 0 ? n.slice(colon + 1) : null
      const byShort = short === null ? undefined : (synced.find((f) => f.name === short) ?? own.filter((f) => !f.alias).find((f) => f.name === short))
      return (exact(n) ?? byShort)?.description ?? ""
    }
    const names = [...new Set([...lastRun, ...own.filter((f) => !f.alias).map((f) => f.name)])].toSorted((a, b) => (a < b ? -1 : a > b ? 1 : 0))
    return names.filter((n) => exact(n)?.userInvocable !== false).map((n): TaskSkill => ({ name: n, description: describe(n) }))
  })
