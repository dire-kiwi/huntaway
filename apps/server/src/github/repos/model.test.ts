import { assert, describe, it } from "@effect/vitest"
import { accountsFromStatus, checkName, checkRepo, ghError, graphqlRepo, latestFirst, restRepo, searchQuery } from "./model.ts"

const pushedAt = (name: string, pushed_at: string | null) => ({
  full_name: name,
  name,
  description: null,
  private: false,
  fork: false,
  archived: false,
  pushed_at,
  url: null,
})

describe("adding a project from GitHub", () => {
  it("validates names, OWNER/REPO strings, search queries, API mapping, sorting, errors, and accounts", () => {
    assert.strictEqual(checkName(" my-repo_1.x "), "my-repo_1.x")
    for (const bad of ["", ".", "..", "a b", "a/b", "é", "a".repeat(101)]) assert.strictEqual(checkName(bad), null, bad)

    for (const [raw, want] of [
      [" dire-kiwi/dkcode ", "dire-kiwi/dkcode"],
      ["o/r.git", "o/r"],
      ["octo-org/.github", "octo-org/.github"],
      ["me/my_repo.v2", "me/my_repo.v2"],
    ] as const)
      assert.strictEqual(checkRepo(raw), want)
    for (const bad of [..." dkcode o/ /r o/r/x -o/r .o/r o/.. o/. o/r;rm https://github.com/o/r github.com/o/r".split(" "), "o/r x"])
      assert.strictEqual(checkRepo(bad), null, bad)

    const owners = ["me", "acme"]
    for (const [q, want] of [
      ["dk", "dk in:name fork:true user:me user:acme"],
      ['web app:x "q"', "web app x q in:name fork:true user:me user:acme"],
      ["jenkinsci/gitlab", "gitlab in:name fork:true user:jenkinsci"],
      ["jenkinsci/", "in:name fork:true user:jenkinsci"],
      ["/gitlab", "gitlab in:name fork:true user:me user:acme"],
      ["  ", null],
      ["::", null],
    ] as const)
      assert.strictEqual(searchQuery(q, owners), want)

    const base = { name: "r", description: null, url: "https://github.com/o/r" }
    const want = { full_name: "o/r", ...base, private: true, fork: false, archived: false, pushed_at: "2026-10-26T23:45:48Z" }
    const r = { ...want, html_url: base.url, owner: { login: "o" } }
    const node = { nameWithOwner: "o/r", ...base, isPrivate: true, isFork: false, isArchived: false, pushedAt: "2026-10-26T23:45:48Z" }
    assert.deepStrictEqual([restRepo(r), restRepo({ name: "r" }), graphqlRepo(node)], [want, null, want])

    const sorted = latestFirst([
      pushedAt("me/old", "2024-01-01T00:00:00Z"),
      pushedAt("org/new", "2026-10-26T00:00:00Z"),
      pushedAt("me/empty", null),
      pushedAt("ORG/new", null),
    ])
    assert.deepStrictEqual(
      sorted.map((x) => x.full_name),
      ["org/new", "me/old", "me/empty"],
    )

    assert.deepStrictEqual([ghError(""), ghError("1\n2\n\n3\n4\n5\n6\n7\n")], ["gh failed", "2 3 4 5 6 7"])
    const ssh =
      "Cloning into '/tmp/x'...\ngit@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.\n\n" +
      "Please make sure you have the correct access rights\nand the repository exists.\nfailed to run git: exit status 128\n"
    assert.strictEqual(
      ghError(ssh),
      "git@github.com: Permission denied (publickey). fatal: Could not read from remote repository. Please make sure you have the correct " +
        "access rights and the repository exists. failed to run git: exit status 128",
    )

    const status = {
      hosts: {
        "github.com": [
          { login: "me", active: true, state: "success" },
          { login: "work", active: false, state: "error" },
        ],
        "ghe.example.com": [{ login: "Me", active: true, state: "success" }],
      },
    }
    assert.deepStrictEqual(accountsFromStatus(status), [
      { account: "ghe.example.com/Me", host: "ghe.example.com", login: "Me", active: true, ok: true },
      { account: "me", host: "github.com", login: "me", active: true, ok: true },
      { account: "work", host: "github.com", login: "work", active: false, ok: false },
    ])
    assert.deepStrictEqual(accountsFromStatus("nope"), [])
  })
})
