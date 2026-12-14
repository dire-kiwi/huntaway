import { assert, describe, it } from "@effect/vitest"
import { readdirSync, readFileSync } from "node:fs"
import { Result } from "effect"
import { toolPrefix } from "../claude/access.ts"
import {
  checkDisabledSkills,
  checkRef,
  checkServerConfig,
  checkServerName,
  checkSkill,
  checkSubdir,
  frontmatter,
  MAX_DESCRIPTION,
  normalizeUrl,
  sourceName,
  validOtherSkill,
} from "./validation.ts"

const ok = <A, E>(r: Result.Result<A, E>): A | undefined => {
  assert.isTrue(Result.isSuccess(r), "expected success")
  return Result.isSuccess(r) ? r.success : undefined
}
const fails = <A, E>(r: Result.Result<A, E>, what: string) => assert.isTrue(Result.isFailure(r), what)
const invocable = (v: string) => frontmatter(`---\nname: x\nuser-invocable: ${v}\n---\n`)?.user_invocable
const long = (n: number) => `---\nname: ok\ndescription: ${"é".repeat(n)}\n---\n`

describe("agent tools' checks", () => {
  it("reads frontmatter and validates skills, servers, clone URLs, refs, subdirs, and shipped skills", () => {
    assert.deepStrictEqual(frontmatter('---\nname: deploy\ndescription: "Deploy the app"\nallowed-tools: Bash\n---\n\nBody\n'), {
      name: "deploy",
      description: "Deploy the app",
      user_invocable: true,
    })
    assert.deepStrictEqual(frontmatter("---\nname: 'x'\ndescription: >\n  Folded\n  text\nother: 1\nuser-invocable: false\n---\n"), {
      name: "x",
      description: "Folded text",
      user_invocable: false,
    })
    for (const v of ["true", "TRUE", "Yes", "on", "1", "true # x", '"true"', "'yes' # x"]) assert.isTrue(invocable(v), v)
    for (const v of ["false", "FALSE", "no", "off", "0", "false # Only the model", "'false'", '"true # x"', "", "# x", "maybe", "true maybe"])
      assert.isFalse(invocable(v), v)
    assert.deepStrictEqual(
      [frontmatter("---\nname: x\n---\n")?.user_invocable, frontmatter("no frontmatter"), frontmatter("---\nname: unterminated\n")],
      [true, null, null],
    )

    ok(checkSkill("---\nname: ok-1\ndescription: d\n---\n"))
    ok(checkSkill(long(MAX_DESCRIPTION)))
    fails(checkSkill("---\nname: Bad Name\ndescription: d\n---\n"), "bad name")
    fails(checkSkill("---\nname: ok\n---\n"), "no description")
    fails(checkSkill("# just markdown"), "no frontmatter")
    fails(checkSkill(long(MAX_DESCRIPTION + 1)), "too long")
    assert.isTrue(validOtherSkill("pdf") && validOtherSkill("my-plugin:do_it") && validOtherSkill("Legacy.Command"))
    assert.isFalse(validOtherSkill("two words") || validOtherSkill("x)") || validOtherSkill("a,b") || validOtherSkill(""))

    const saved = ["old one", "other bad", "pdf"]
    assert.deepStrictEqual(ok(checkDisabledSkills(saved, ["docx", "old one", "other bad", "pdf"])), ["docx", "old one", "other bad", "pdf"])
    assert.deepStrictEqual(ok(checkDisabledSkills(saved, ["other bad"])), ["other bad"])
    fails(checkDisabledSkills(saved, ["new bad", "pdf"]), "a new bad name")

    assert.strictEqual(ok(checkServerConfig({ url: "https://x" }))?.type, "http")
    assert.strictEqual(ok(checkServerConfig({ command: "npx", args: ["-y", "pkg"] }))?.type, "stdio")
    assert.strictEqual(ok(checkServerConfig({ command: "x", timeout: 5 }))?.["timeout"], 5)
    fails(checkServerConfig({ type: "stdio" }), "no command")
    fails(checkServerConfig({ command: "x", args: "-y" }), "args a string")
    fails(checkServerConfig({ url: "https://x", headers: { a: 1 } }), "a header not a string")
    fails(checkServerConfig({ type: "ws", url: "x" }), "ws")
    fails(checkServerConfig("x"), "not an object")
    fails(checkServerName("huntaway"), "the board's")
    fails(checkServerName("has space"), "a space")
    ok(checkServerName("my-server_2"))
    assert.deepStrictEqual([toolPrefix("claude.ai Google Drive"), toolPrefix("my-server_2")], ["mcp__claude_ai_Google_Drive", "mcp__my-server_2"])

    assert.strictEqual(ok(normalizeUrl("danyuchn/asd-ste100-skill")), "https://github.com/danyuchn/asd-ste100-skill")
    assert.strictEqual(ok(normalizeUrl(" owner/repo.git ")), "https://github.com/owner/repo")
    for (const same of ["https://github.com/o/r", "git@github.com:o/r.git", "ssh://git@host/o/r", "/srv/repo"]) assert.strictEqual(ok(normalizeUrl(same)), same)
    for (const bad of [
      "",
      "  ",
      "--upload-pack=x",
      "-c",
      "ext::sh -c id",
      "ext::sh%20-c%20id",
      "fd::3",
      "ftp://x/y",
      "a/b/c",
      "../x",
      "owner",
      "https://x y",
      "a/b\nc",
      "./rel/path",
    ]) {
      fails(normalizeUrl(bad), `[${bad}]`)
    }
    assert.deepStrictEqual([ok(checkRef(null)), ok(checkRef("  ")), ok(checkRef("v1.2/x"))], [null, null, "v1.2/x"])
    for (const bad of ["--foo", "a b", "a..b", "/x", "a;b"]) fails(checkRef(bad), bad)
    assert.deepStrictEqual(
      [sourceName("https://github.com/o/my-skills.git"), sourceName("git@host:o/r"), sourceName("/srv/repos/skills/")],
      ["my-skills", "r", "skills"],
    )
    assert.deepStrictEqual(
      [ok(checkSubdir(" /skills/en/ ")), ok(checkSubdir("./skills//en")), ok(checkSubdir("")), ok(checkSubdir(null))],
      ["skills/en", "skills/en", null, null],
    )
    for (const bad of ["../x", "skills/../..", ".git", "a\\b", "a\u0000b"]) fails(checkSubdir(bad), bad)

    const root = new URL("../../../../../skills/", import.meta.url)
    const names = readdirSync(root, { withFileTypes: true })
      .filter((d) => d.isDirectory())
      .map((d) => d.name)
    assert.includeMembers(names, ["learning-guide", "learning-quiz"])
    for (const name of names) assert.strictEqual(ok(checkSkill(readFileSync(new URL(`${name}/SKILL.md`, root), "utf8")))?.name, name)
  })
})
