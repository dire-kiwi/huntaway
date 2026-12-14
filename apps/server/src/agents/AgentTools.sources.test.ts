import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import type { SkillSourceSynced } from "@huntaway/contracts"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { AgentTools } from "./AgentTools.ts"
import { AgentToolsRepo } from "./AgentToolsRepo.ts"
import { errorTag, skillMd, writeFile } from "./tests/helpers.ts"

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) => effect.pipe(Effect.scoped, Effect.provide(TestBoard()))
const commit = (dir: string, message: string) => Effect.andThen(git(dir, ["add", "-A"]), git(dir, ["commit", "-q", "-m", message]))
const failAs = <A, E extends { readonly _tag: string }, R>(eff: Effect.Effect<A, E, R>, want: string) =>
  Effect.map(errorTag(eff), (got) => assert.strictEqual(got, want))
const read = (p: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => fs.readFileString(p))
const exists = (p: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => fs.exists(p))
const repoWith = (files: Record<string, string>) =>
  Effect.gen(function* () {
    const dir = `${yield* tempDir}/repo`
    yield* (yield* FileSystem.FileSystem).makeDirectory(dir, { recursive: true }).pipe(Effect.orDie)
    yield* git(dir, ["init", "-q", "-b", "main"])
    for (const [path, content] of Object.entries(files)) yield* writeFile(`${dir}/${path}`, content)
    yield* commit(dir, "init")
    return dir
  })

describe("skill sources", () => {
  it.effect("adds, updates, moves, replaces, and removes a source while preserving switches and whole folders", () =>
    run(
      Effect.gen(function* () {
        const tools = yield* AgentTools
        const repo = yield* AgentToolsRepo
        const fs = yield* FileSystem.FileSystem
        const dataDir = yield* DataDir
        const source = yield* repoWith({
          "SKILL.md": skillMd("ste-writer", "Writes in STE"),
          "scripts/lint.py": "print('lint')\n",
          "references/rules.md": "rules\n",
        })
        const clones = dataDir.file("skill-sources")
        const profile = (yield* (yield* Profiles).create({ name: "p" })).id
        const project = (yield* (yield* Projects).create({ profile_id: profile, name: "x", key: "X", repo_path: `${yield* tempDir}/x` })).id
        const task = yield* (yield* Tasks).create({ project_id: project, title: "A" }, Actor.user)

        let v: SkillSourceSynced = yield* tools.addSource({ url: source })
        const sourceId = v.source.id
        const skillId = v.skills[0]?.id ?? ""
        assert.deepStrictEqual(
          [v.source.name, v.skills[0]?.name, v.skills[0]?.source_id, v.skills[0]?.description],
          ["repo", "ste-writer", sourceId, "Writes in STE"],
        )
        assert.deepStrictEqual([yield* exists(`${clones}/${sourceId}/scripts/lint.py`), yield* exists(`${clones}/${sourceId}.new`)], [true, false])
        yield* failAs(tools.addSource({ url: source }), "ToolConflict")
        yield* failAs(tools.addSource({ url: source, ref: "nope" }), "SourceFailed")
        yield* failAs(tools.addSource({ url: "ext::sh -c id" }), "ToolInvalid")
        yield* failAs(tools.addSource({ url: yield* tempDir }), "SourceFailed")
        assert.strictEqual((yield* repo.sources).length, 1)

        const skillsDir = `${dataDir.projectDir(project)}/agent/.claude/skills/ste-writer`
        assert.isNull((yield* tools.forRun(task)).skills_dir)
        yield* tools.setSwitch({ scope: "profile", scope_id: profile, source_id: sourceId, enabled: true })
        assert.isTrue((yield* repo.switches("profile", profile))[skillId])
        assert.isNotNull((yield* tools.forRun(task)).skills_dir)
        assert.deepStrictEqual(
          [yield* read(`${skillsDir}/scripts/lint.py`), yield* read(`${skillsDir}/references/rules.md`), yield* exists(`${skillsDir}/.git`)],
          ["print('lint')\n", "rules\n", false],
        )
        yield* tools.setSwitch({ scope: "project", scope_id: project, item_id: skillId, enabled: false })
        assert.isNull((yield* tools.forRun(task)).skills_dir)
        yield* tools.setSwitch({ scope: "project", scope_id: project, item_id: skillId, enabled: null })
        yield* failAs(tools.setSwitch({ scope: "profile", scope_id: profile, source_id: "missing", enabled: true }), "ToolNotFound")
        yield* failAs(tools.updateSkill(null, skillId, { content: skillMd("ste-writer", "mine") }), "ToolInvalid")
        yield* failAs(tools.removeSkill(null, skillId), "ToolInvalid")
        yield* failAs(tools.addSkill(null, { content: skillMd("ste-writer", "x") }), "ToolConflict")

        yield* writeFile(`${source}/scripts/lint.py`, "print('lint 2')\n")
        yield* fs.remove(`${source}/references/rules.md`)
        yield* writeFile(`${source}/SKILL.md`, skillMd("ste-writer", "Writes better"))
        yield* commit(source, "more")
        v = yield* tools.updateSource(sourceId)
        assert.deepStrictEqual([v.skills.length, v.skills[0]?.id, v.skills[0]?.description, v.source.error], [1, skillId, "Writes better", null])
        yield* tools.forRun(task)
        assert.deepStrictEqual([yield* read(`${skillsDir}/scripts/lint.py`), yield* exists(`${skillsDir}/references/rules.md`)], ["print('lint 2')\n", false])

        const moved = `${source}-moved`
        yield* fs.rename(source, moved)
        yield* failAs(tools.updateSource(sourceId), "SourceFailed")
        assert.include((yield* repo.source(sourceId))?.error ?? "", "couldn't clone")
        assert.deepStrictEqual(
          [(yield* repo.skillsOfSource(sourceId)).length, yield* exists(`${clones}/${sourceId}/scripts/lint.py`), yield* exists(`${clones}/${sourceId}.new`)],
          [1, true, false],
        )
        yield* fs.rename(moved, source)

        yield* fs.makeDirectory(`${source}/skills/ste-writer`, { recursive: true })
        for (const entry of ["SKILL.md", "scripts"]) yield* git(source, ["mv", entry, `skills/ste-writer/${entry}`])
        yield* git(source, ["commit", "-q", "-m", "move"])
        v = yield* tools.updateSource(sourceId)
        assert.deepStrictEqual([v.skills.length, v.skills[0]?.id, v.source.notes, (yield* repo.switches("profile", profile))[skillId]], [1, skillId, [], true])
        yield* tools.forRun(task)
        assert.strictEqual(yield* read(`${skillsDir}/scripts/lint.py`), "print('lint 2')\n")

        yield* git(source, ["rm", "-rq", "skills/ste-writer"])
        yield* writeFile(`${source}/skills/fresh/SKILL.md`, skillMd("fresh", "New"))
        yield* commit(source, "restructure")
        v = yield* tools.updateSource(sourceId)
        assert.deepStrictEqual(
          [v.skills.map((s) => s.name), yield* repo.switches("profile", profile), (yield* tools.forRun(task)).skills_dir, yield* exists(skillsDir)],
          [["fresh"], {}, null, false],
        )

        yield* tools.removeSource(sourceId)
        assert.deepStrictEqual([yield* repo.sources, yield* repo.skills(null), yield* exists(`${clones}/${sourceId}`)], [[], [], false])
        yield* failAs(tools.removeSource(sourceId), "ToolNotFound")
      }),
    ),
  )

  it.effect("handles name collisions, cyclic/swapped renames, and subfolder sources (HA-311)", () =>
    run(
      Effect.gen(function* () {
        const tools = yield* AgentTools
        const repo = yield* AgentToolsRepo
        const fs = yield* FileSystem.FileSystem

        yield* tools.addSkill(null, { content: skillMd("ste-writer", "mine") })
        const e = yield* Effect.flip(tools.addSource({ url: yield* repoWith({ "SKILL.md": skillMd("ste-writer", "Writes in STE") }) }))
        assert.strictEqual(e._tag, "ToolInvalid")
        const reason = e._tag === "ToolInvalid" ? e.reason : ""
        assert.isTrue(reason.includes("no skills found") && reason.includes("already on this host"), reason)
        assert.deepStrictEqual(
          [yield* repo.sources, yield* fs.readDirectory((yield* DataDir).file("skill-sources")).pipe(Effect.orElseSucceed(() => []))],
          [[], []],
        )

        const source = yield* repoWith(Object.fromEntries(["alpha", "beta", "gamma"].map((n) => [`skills/${n}/SKILL.md`, skillMd(n, n)])))
        let v = yield* tools.addSource({ url: source })
        const before = new Map(v.skills.map((k) => [k.name, k.id]))
        const profile = (yield* (yield* Profiles).create({ name: "p" })).id
        yield* tools.setSwitch({ scope: "profile", scope_id: profile, source_id: v.source.id, enabled: true })
        const rename = (dir: string, name: string) => writeFile(`${source}/skills/${dir}/SKILL.md`, skillMd(name, "renamed"))
        yield* rename("alpha", "beta")
        yield* rename("beta", "gamma")
        yield* rename("gamma", "alpha")
        yield* commit(source, "rotate")
        v = yield* tools.updateSource(v.source.id)
        assert.deepStrictEqual(v.source.notes, [])
        assert.deepStrictEqual(
          v.skills.map((k) => `${k.name}:${k.id}`),
          [`alpha:${before.get("gamma")}`, `beta:${before.get("alpha")}`, `gamma:${before.get("beta")}`],
        )
        const on = yield* repo.switches("profile", profile)
        assert.isTrue([...before.values()].every((id) => on[id] === true))

        yield* rename("alpha", "alpha")
        yield* rename("gamma", "beta")
        yield* commit(source, "swap")
        v = yield* tools.updateSource(v.source.id)
        assert.deepStrictEqual([v.source.notes, v.skills.length, Object.keys(yield* repo.switches("profile", profile)).length], [[], 3, 3])
        yield* tools.addSkill(null, { content: skillMd("delta", "mine") })
        yield* rename("alpha", "delta")
        yield* commit(source, "clash")
        v = yield* tools.updateSource(v.source.id)
        assert.isTrue(v.skills.length === 2 && (v.source.notes[0] ?? "").includes("already on this host"))

        const files: Record<string, string> = {}
        for (const lang of ["en", "zh"]) {
          for (const name of ["research", "research-deep"]) files[`skills/research-${lang}/${name}/SKILL.md`] = skillMd(name, `${name} in ${lang}`)
          files[`skills/research-${lang}/research/scripts/run.sh`] = `echo ${lang}\n`
        }
        const subRepo = yield* repoWith(files)
        const sv = yield* tools.addSource({ url: subRepo, subdir: "skills/research-zh/" })
        assert.deepStrictEqual(
          [sv.source.subdir, sv.source.notes, sv.skills.map((s) => `${s.name}:${s.description}`)],
          ["skills/research-zh", [], ["research:research in zh", "research-deep:research-deep in zh"]],
        )
        yield* failAs(tools.addSource({ url: subRepo, subdir: "skills/research-zh" }), "ToolConflict")
        yield* failAs(tools.addSource({ url: subRepo, subdir: "skills/research-fr" }), "SourceFailed")
        yield* fs.symlink(`${subRepo}/skills`, `${subRepo}/linked`)
        yield* commit(subRepo, "link")
        yield* failAs(tools.addSource({ url: subRepo, subdir: "linked/research-en" }), "SourceFailed")
        assert.strictEqual((yield* repo.sources).length, 2)

        yield* writeFile(`${subRepo}/skills/research-zh/research/SKILL.md`, skillMd("research", "updated in zh"))
        yield* writeFile(`${subRepo}/skills/research-en/research-report/SKILL.md`, skillMd("research-report", "report in en"))
        yield* commit(subRepo, "more")
        const u = yield* tools.updateSource(sv.source.id)
        assert.deepStrictEqual(
          u.skills.map((s) => `${s.name}:${s.description}`),
          ["research:updated in zh", "research-deep:research-deep in zh"],
        )
        assert.strictEqual(yield* read(`${(yield* DataDir).file("skill-sources")}/${sv.source.id}/skills/research-zh/research/scripts/run.sh`), "echo zh\n")
      }),
    ),
  )
})
