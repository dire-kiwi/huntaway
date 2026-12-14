import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, layer } from "@effect/vitest"
import { Effect, FileSystem, Option, Schema } from "effect"
import { git, tempDir } from "@huntaway/testing"
import { errorTag, skillMd, writeFile } from "../tests/helpers.ts"
import { copySkill, discover } from "./files.ts"
import { claudeSkills } from "./taskSkills.ts"

const writeMap = (base: string, entries: Record<string, string>) =>
  Effect.forEach(Object.entries(entries), ([rel, content]) => writeFile(`${base}/${rel}`, content), { concurrency: 1 })
const put = (base: string, items: ReadonlyArray<readonly [string, string, string, string?]>) =>
  Effect.forEach(items, ([rel, n, d, x]) => writeFile(`${base}/${rel}/SKILL.md`, skillMd(n, d, x ?? "")), { concurrency: 1 })
const H = "user-invocable: false\n"

layer(NodeServices.layer)("agent tools' files", (it) => {
  it.effect("discovers skills, handles root repos and symlinks, and syncs skill folders cleanly", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const root = yield* tempDir
      yield* writeMap(root, {
        "skills/alpha/SKILL.md": skillMd("alpha", "A"),
        "skills/alpha/nested/SKILL.md": skillMd("inside-alpha", "Belongs to alpha"),
        "skills/beta/SKILL.md": skillMd("beta", "B"),
        ".claude/skills/alpha/SKILL.md": skillMd("alpha", "A again"),
        ".claude/skills/gamma/SKILL.md": skillMd("gamma", "G"),
        "skills/bad/SKILL.md": "no frontmatter",
        "skills/Upper/SKILL.md": skillMd("Upper Case", "x"),
        "node_modules/pkg/SKILL.md": skillMd("from-node-modules", "x"),
        ".git/hooks/SKILL.md": skillMd("from-git", "x"),
        ".hidden/SKILL.md": skillMd("from-hidden", "x"),
      })
      const { found, notes } = yield* discover(fs, root)
      assert.deepStrictEqual(
        [found.map((f) => `${f.path}:${f.name}`), found[0]?.content, notes.length],
        [["skills/alpha:alpha", "skills/beta:beta", ".claude/skills/gamma:gamma"], skillMd("alpha", "A"), 3],
      )
      assert.isTrue(
        notes.some((n) => n.startsWith("skills/bad:")) &&
          notes.some((n) => n.startsWith("skills/Upper:")) &&
          notes.some((n) => n.startsWith(".claude/skills/alpha:") && n.includes("another skill is named alpha")),
        String(notes),
      )

      const single = `${yield* tempDir}/repo`
      yield* fs.makeDirectory(single, { recursive: true })
      yield* git(single, ["init", "-q", "-b", "main"])
      yield* writeMap(single, { "SKILL.md": skillMd("ste-writer", "Writes in STE"), "scripts/lint.py": "print('lint')\n", "references/rules.md": "rules\n" })
      yield* git(single, ["add", "."])
      yield* git(single, ["commit", "-q", "-m", "init"])
      const one = yield* discover(fs, single)
      assert.deepStrictEqual([one.found.map((f) => `${f.path}:${f.name}`), one.notes], [[":ste-writer"], []])

      const linked = yield* tempDir
      yield* fs.makeDirectory(`${linked}/s`)
      yield* writeFile(`${linked}/elsewhere/SKILL.md`, skillMd("linked", "x"))
      yield* fs.symlink(`${linked}/elsewhere/SKILL.md`, `${linked}/s/SKILL.md`)
      yield* fs.symlink(`${linked}/elsewhere`, `${linked}/dir-link`)
      assert.deepStrictEqual(
        [(yield* discover(fs, linked)).found.map((f) => f.path), yield* errorTag(discover(fs, linked, "dir-link"))],
        [["elsewhere"], "SourceFailed"],
      )

      const copyRoot = yield* tempDir
      const [from, to] = [`${copyRoot}/from`, `${copyRoot}/to`]
      yield* writeMap(copyRoot, {
        "from/SKILL.md": "skill",
        "from/scripts/run.sh": "#!/bin/sh\n",
        "from/.git/config": "secret",
        "to/gone.txt": "x",
        "to/scripts": "was a file",
      })
      yield* fs.symlink("/etc/hostname", `${from}/link`)
      yield* fs.symlink("/etc", `${from}/linked-dir`)
      yield* copySkill(fs, from, to)
      assert.deepStrictEqual([yield* fs.readFileString(`${to}/SKILL.md`), yield* fs.readFileString(`${to}/scripts/run.sh`)], ["skill", "#!/bin/sh\n"])
      for (const gone of ["gone.txt", ".git", "link", "linked-dir"]) assert.isTrue(Option.isNone(yield* fs.lstat(`${to}/${gone}`).pipe(Effect.option)), gone)

      const old = 1_577_836_800
      yield* fs.utimes(`${to}/SKILL.md`, old, old)
      yield* copySkill(fs, from, to)
      assert.strictEqual(Option.getOrNull((yield* fs.stat(`${to}/SKILL.md`)).mtime)?.getTime(), old * 1000)
      yield* writeFile(`${from}/SKILL.md`, "skill 2")
      yield* copySkill(fs, from, to)
      assert.strictEqual(yield* fs.readFileString(`${to}/SKILL.md`), "skill 2")

      for (const perms of [0o644, 0o755]) {
        yield* fs.chmod(`${from}/scripts/run.sh`, perms)
        yield* copySkill(fs, from, to)
        assert.strictEqual((yield* fs.stat(`${to}/scripts/run.sh`)).mode & 0o777, perms)
      }
    }).pipe(Effect.scoped),
  )

  it.effect("lists a Claude task's skills across personal, repo, and installed plugin scopes", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const root = yield* tempDir
      const [config, repo, main] = [`${root}/config`, `${root}/repo`, `${root}/main`]
      const cache = `${config}/plugins/cache/market`
      yield* put(`${config}/skills`, [
        ["mine", "mine", "My own"],
        ["x", "review", "Personal x"],
        ["synced/bucket/pdf", "pdf", "PDFs"],
      ])
      yield* put(`${repo}/.claude/skills`, [
        ["repo-skill", "repo-skill", "From the repository"],
        ["user-only", "user-only", "User only", "disable-model-invocation: true\n"],
        ["hidden", "hidden", "Hidden", H],
        ["aaa-draft", "deploy", "Draft"],
        ["deploy", "deploy", "Deploy"],
        ["aab-hidden", "deploy2", "Hidden draft", H],
        ["deploy2", "deploy2", "Deploy 2"],
        ["review", "review", "Review"],
        ["source", "alias-hidden", "Hidden", H],
      ])
      yield* put(cache, [
        ["plug/1.0.0/skills/lint", "lint", "Old lints", H],
        ["plug/2.0.0/skills/lint", "lint", "Lints"],
        ["plug/2.0.0/skills/source-qualified", "plug:alias-qualified", "Hidden", H],
        ["plug/2.0.0/skills/psrc", "alias-plugin", "Hidden", "user-invocable: no\n"],
        ["upgraded/1.0.0/skills/review", "review", "Old review"],
        ["upgraded/2.0.0/skills/review", "review", "Review", H],
        ["upgraded/1.0.0/skills/fixed", "fixed", "Old fixed", H],
        ["upgraded/2.0.0/skills/fixed", "fixed", "Fixed"],
        ["scoped/0.9.0/skills/review", "review", "User's", H],
        ["scoped/1.0.0/skills/review", "review", "Elsewhere", H],
        ["scoped/2.0.0/skills/review", "review", "Here"],
        ["scoped/1.0.0/skills/hidden", "hidden", "Elsewhere"],
        ["scoped/2.0.0/skills/hidden", "hidden", "Here", H],
      ])
      yield* fs.makeDirectory(`${config}/skills/not-a-skill`, { recursive: true })
      const installed = {
        version: 2,
        plugins: {
          "plug@market": [{ scope: "user", installPath: `${cache}/plug/2.0.0` }],
          "upgraded@market": [{ scope: "user", installPath: `${cache}/upgraded/2.0.0` }],
          "scoped@market": [
            { scope: "project", projectPath: main, installPath: `${cache}/scoped/2.0.0` },
            { scope: "project", projectPath: `${root}/elsewhere`, installPath: `${cache}/scoped/1.0.0` },
            { scope: "user", installPath: `${cache}/scoped/0.9.0` },
          ],
        },
      }
      yield* writeFile(
        `${config}/plugins/installed_plugins.json`,
        yield* Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(installed).pipe(Effect.orDie),
      )

      const lastRun =
        "code-review anthropic-skills:pdf plug:lint upgraded:review upgraded:fixed hidden user-only deploy alias-hidden plug:alias-qualified plug:alias-plugin scoped:review scoped:hidden".split(
          " ",
        )
      const want =
        "aaa-draft=Draft|anthropic-skills:pdf=PDFs|code-review=|deploy=Deploy|deploy2=Deploy 2|mine=My own|plug:lint=Lints|repo-skill=From the repository|review=Review|scoped:review=Here|upgraded:fixed=Fixed|user-only=User only|x=Personal x"
      assert.deepStrictEqual(
        (yield* claudeSkills(fs, config, [repo], main, lastRun)).map((s) => `${s.name}=${s.description}`),
        want.split("|"),
      )
      assert.deepStrictEqual(yield* claudeSkills(fs, config, [], null, []), [
        { name: "mine", description: "My own" },
        { name: "x", description: "Personal x" },
      ])
    }).pipe(Effect.scoped),
  )
})
