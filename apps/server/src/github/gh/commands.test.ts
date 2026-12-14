import { assert, describe, it } from "@effect/vitest"
import { Result } from "effect"
import { branchName, clip, command, MAX_OUTPUT, merges, prFromUrl } from "./commands.ts"
import type { ToolArgs } from "./commands.ts"

const built = (tool: string, a: ToolArgs) => {
  const c = command(tool, a)
  return Result.isSuccess(c) ? c.success : assert.fail(`${tool} ${c.failure}`)
}
const args = (tool: string, a: ToolArgs) => built(tool, a).args
const refused = (tool: string, a: ToolArgs) => Result.isFailure(command(tool, a))
const gh = (a: ReadonlyArray<string>) => merges("gh", { args: a }, "")
const apiMerges = (a: ToolArgs, json: string) => merges("api", a, json)

describe("the gh tools' commands", () => {
  it("builds every tool's command with --flag=value and refuses bad targets", () => {
    const full = { pr: "3", repo: "o/r", issue: "4", body: "b", title: "t", run_id: "5", endpoint: "user", args: ["status"] }
    const tools =
      "pr_create pr_view pr_list pr_checks pr_diff pr_comment pr_edit pr_merge issue_view issue_list issue_create issue_comment run_list run_view api gh git_push"
    for (const tool of tools.split(" ")) assert.isFalse(refused(tool, full), tool)
    assert.isTrue(refused("no_such_tool", full))

    assert.deepStrictEqual(args("pr_create", {}), ["pr", "create", "--fill"])
    const create = built("pr_create", { title: "Fix it", body: "- one\n", base: "master", draft: true, repo: "o/r" })
    assert.deepStrictEqual([create.args, create.repo], [["pr", "create", "--title=Fix it", "--body=- one\n", "--base=master", "--draft"], "o/r"])
    const api = built("api", { endpoint: "repos/{owner}/{repo}/pulls", repo: "cli/cli" })
    assert.deepStrictEqual([api.args, api.repo], [["api", "repos/{owner}/{repo}/pulls"], "cli/cli"])
    assert.deepStrictEqual(args("pr_merge", { pr: "12", repo: "o/r", delete_branch: true }), "pr merge 12 --repo=o/r --merge --delete-branch".split(" "))
    assert.deepStrictEqual(args("pr_edit", { body: "" }), ["pr", "edit", "--body="])
    assert.deepStrictEqual(args("pr_edit", { pr: "1", title: "T" }), ["pr", "edit", "1", "--title=T"])
    assert.deepStrictEqual(built("pr_checks", {}).okCodes, [0, 8])
    assert.deepStrictEqual(
      args("api", { endpoint: "repos/{owner}/{repo}/issues", fields: { title: "@x" }, paginate: true }),
      "api repos/{owner}/{repo}/issues --raw-field title=@x --paginate".split(" "),
    )
    assert.deepStrictEqual(
      args("api", { endpoint: "graphql", fields: { n: 2, b: true, z: null } }),
      "api graphql --field b=true --field n=2 --field z=null".split(" "),
    )
    assert.deepStrictEqual(args("issue_create", { title: "T", labels: ["a", "b"] }), "issue create --title=T --body= --label=a --label=b".split(" "))
    const push = built("git_push", { repo: "ignored" })
    assert.deepStrictEqual([push.program, push.args], ["git", ["push", "-u", "origin", "HEAD"]])
    assert.deepStrictEqual(args("git_push", { branch: "ia/x-1_fix.it" }), ["push", "-u", "origin", "ia/x-1_fix.it"])

    for (const [tool, a] of [
      ["pr_create", { body: "x" }],
      ["pr_merge", { pr: "12" }],
      ["pr_merge", { pr: "feature", repo: "o/r" }],
      ["pr_edit", { pr: "1" }],
      ["pr_view", { pr: "-R evil.example.com/o/r" }],
      ["api", { endpoint: "x", fields: { a: [1] } }],
      ["run_view", { run_id: "1; rm" }],
      ["gh", { args: [] }],
      ["gh", { args: ["auth", "token"] }],
    ] as ReadonlyArray<readonly [string, ToolArgs]>)
      assert.isTrue(refused(tool, a), tool)
  })

  it("validates branch names, detects merge calls, parses PR URLs, and clips output", () => {
    const bad = "+HEAD:refs/heads/master|HEAD:master|:master|-f|a b|a..b|x^*|+master|a[b|@|a@{1}|a/.b|a.lock|a/|a.|a//b|a\tb|a\u0085b"
    for (const b of [...bad.split("|"), "x^", "*"]) assert.isTrue(refused("git_push", { branch: b }), b)
    for (const good of "feature/c++ HEAD v1.2 a@b x+".split(" ")) assert.deepStrictEqual(args("git_push", { branch: good }), ["push", "-u", "origin", good])
    assert.isFalse(branchName(""))

    assert.isTrue(merges("pr_merge", { pr: "1" }, ""))
    const mergeCmds = [
      "pr merge 1 --squash",
      "--help pr merge",
      "pr --repo=o/r merge 1 --merge",
      "pr -R o/r merge 1",
      "api --method PUT repos/o/r/pulls/1/merge",
      "api -X PUT repos/o/r/pulls/1/merge",
      "api graphql --method POST --input /x/payload.json",
      "api graphql --input=/x/p.json",
      "api graphql -F query=@/x/query.graphql",
      "api graphql --field=query=@q",
    ]
    for (const c of mergeCmds) assert.isTrue(gh(c.split(" ")), c)
    assert.isTrue(gh(["api", "graphql", "-f", "query=mutation { mergePullRequest(input: {}) { clientMutationId } }"]))
    assert.isTrue(apiMerges({ endpoint: "repos/o/r/pulls/1/merge", method: "PUT" }, '{"endpoint":"repos/o/r/pulls/1/merge","method":"PUT"}'))
    assert.isTrue(apiMerges({}, '{"endpoint":"graphql","fields":{"query":"mutation { enablePullRequestAutoMerge(input: {}) { clientMutationId } }"}}'))
    assert.isTrue(apiMerges({}, '{"endpoint":"repos/o/r/pulls/1/merge"}'))
    assert.isFalse(gh(["api", "repos/o/r/pulls/1"]) || gh(["api", "graphql", "-f", "query={ viewer { login } }", "-F", "n=1"]) || gh(["pr", "view", "1"]))
    assert.isFalse(apiMerges({}, '{"endpoint":"repos/o/r/issues","fields":{"body":"@someone"}}'))
    assert.isFalse(merges("pr_view", { pr: "1" }, "") || merges("pr_checks", { pr: "merge" }, ""))

    assert.deepStrictEqual(prFromUrl("https://github.com/o/r/pull/12\n"), ["12", "o/r"])
    assert.deepStrictEqual(prFromUrl("https://ghe.example.com/o/r/pull/3"), ["3", "ghe.example.com/o/r"])
    assert.deepStrictEqual([prFromUrl("https://github.com/o/r/issues/3"), prFromUrl("no pull request")], [null, null])

    assert.strictEqual(clip("short"), "short")
    const long = "é".repeat(MAX_OUTPUT)
    const c = clip(long)
    assert.isTrue(new TextEncoder().encode(c).length < new TextEncoder().encode(long).length && c.includes("bytes cut") && !c.includes("\ufffd"))
  })
})
