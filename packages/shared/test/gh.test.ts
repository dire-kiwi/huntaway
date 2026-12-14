import { assert, describe, it } from "vite-plus/test"
import {
  accountEnv,
  accountName,
  checkGitUrls,
  checkTargets,
  extraHeaderResets,
  helpCommand,
  hostsYml,
  noRepoCommands,
  parseAccount,
  parseHelp,
  refuse,
  repoCommands,
  shimScript,
  TOKEN_VARS,
} from "../src/gh.ts"
import type { CommandHelp } from "../src/gh.ts"

const account = (s: string) => parseAccount(s) ?? assert.fail(`not an account: ${s}`)
const hostAndLogin = (s: string) => {
  const x = parseAccount(s)
  return x === null ? null : [x.host, x.login]
}
const reaches = (name: string, a: ReadonlyArray<string>, repo: string | null) => checkTargets(account(name), a, repo, null) === null

describe("gh's commands no agent gets", () => {
  it("refuses token-leaking and config-mutating commands", () => {
    for (const refused of [
      ["auth", "token"],
      ["auth", "status", "--show-token"],
      ["--help", "auth", "token"],
      ["extension", "install", "o/gh-x"],
      ["ext", "install", "o/gh-x"],
      ["alias", "set", "co", "!sh -c x"],
      ["config", "set", "editor", "x"],
      ["-R", "o/r", "auth", "token"],
      ["config", "get", "-h", "github.com", "oauth_token"],
      ["config", "get", "oauth_token", "--host=github.com"],
      ["config", "get", "-hgithub.com", "user"],
      ["config", "get", "oauth_token"],
      ["config", "--host=github.com", "get", "oauth_token"],
      ["config", "-hgithub.com", "get", "oauth_token"],
      ["config", "--host", "github.com", "get", "oauth_token"],
      ["config", "--help", "get", "-h", "github.com", "user"],
      ["alias", "--help", "set", "co", "!sh"],
      ["pr", "checkout", "1", "--recurse-submodules"],
    ]) {
      const e = refuse(refused) ?? ""
      assert.isTrue(
        e.includes("isn't available to agents") || e.includes("put gh's command first") || e.includes("put the subcommand"),
        `${refused.join(" ")}: ${e}`,
      )
    }
    for (const allowed of [["release", "list"], ["--version"], ["alias", "list"], ["config", "get", "editor"], ["issue", "create", "--title", "auth"], []])
      assert.isNull(refuse(allowed), String(allowed))
  })
})

describe("accounts", () => {
  it("parses account names and builds isolated env and hosts.yml", () => {
    assert.deepStrictEqual(hostAndLogin(" octocat "), ["github.com", "octocat"])
    assert.deepStrictEqual(hostAndLogin("GHE.example.com/me_corp"), ["ghe.example.com", "me_corp"])
    assert.strictEqual(accountName(account("ghe.example.com/me")), "ghe.example.com/me")
    assert.strictEqual(accountName(account("github.com/octocat")), "octocat")
    for (const bad of ["", "-x", "a b", "a/b/c", "/x", "x/", "o;rm", "--user=x"]) assert.isNull(hostAndLogin(bad), bad)

    for (const [name, host] of [
      ["me", "github.com"],
      ["acme.ghe.com/me", "acme.ghe.com"],
      ["ghe.example.com/me", "ghe.example.com"],
    ] as const) {
      const env: Record<string, string | undefined> = {
        GH_TOKEN: "ambient",
        GITHUB_TOKEN: "ambient",
        GH_ENTERPRISE_TOKEN: "ambient",
        GH_HOST: "elsewhere",
        GH_REPO: "evil.example.com/o/r",
        ...accountEnv(account(name), "/x/gh-config", true),
      }
      assert.strictEqual(env["GH_HOST"], host, name)
      assert.strictEqual(env["GH_CONFIG_DIR"], "/x/gh-config")
      for (const v of [...TOKEN_VARS, "GH_REPO"]) assert.isTrue(v in env && env[v] === undefined, `${name} ${v}`)
      assert.strictEqual(env["DBUS_SESSION_BUS_ADDRESS"], "disabled:")
      assert.isFalse("DBUS_SESSION_BUS_ADDRESS" in accountEnv(account(name), "/x", false))
      const hosts = hostsYml(account(name), "tok_123")
      assert.isTrue(
        hosts.startsWith(`"${host}":\n`) &&
          hosts.split("tok_123").length - 1 === 2 &&
          hosts.split("\n").filter((l) => l !== "" && !l.startsWith(" ")).length === 1,
        hosts,
      )
    }
  })
})

const HELP: ReadonlyArray<readonly [string, string]> = [
  [
    "pr view",
    "USAGE\n  gh pr view [<number> | <url> | <branch>] [flags]\nFLAGS\n  -c, --comments  View\n  -q, --jq expression  Filter\n      --json fields  Output\n  -w, --web  Open\nINHERITED FLAGS\n  -R, --repo [HOST/]OWNER/REPO  Select\n",
  ],
  [
    "issue comment",
    "USAGE\n  gh issue comment {<number> | <url>} [flags]\nFLAGS\n  -b, --body text  Body\n  -F, --body-file file  File\n  -e, --editor  Editor\nINHERITED FLAGS\n  -R, --repo [HOST/]OWNER/REPO  Select\n",
  ],
  ["issue transfer", "USAGE\n  gh issue transfer {<number> | <url>} <destination-repo> [flags]\nINHERITED FLAGS\n  -R, --repo [HOST/]OWNER/REPO  Select\n"],
  [
    "repo edit",
    "USAGE\n  gh repo edit [<repository>] [flags]\nFLAGS\n      --add-topic strings  Add\n  -d, --description string  Desc\n      --enable-wiki  Wiki\n  -h, --homepage URL  Home\n      --template  Tpl\n",
  ],
  ["search code", "USAGE\n  gh search code <query> [flags]\nFLAGS\n  -q, --jq expression  Filter\n  -R, --repo OWNER/REPO  Repo\n  -w, --web  Open\n"],
  [
    "api",
    "USAGE\n  gh api <endpoint> [flags]\nFLAGS\n  -F, --field key=value  Field\n  -H, --header key:value  Header\n      --hostname string  Host\n  -i, --include  Inc\n  -X, --method string  Method\n      --paginate  Page\n  -f, --raw-field key=value  Raw\n",
  ],
  ["repo clone", "USAGE\n  gh repo clone <repository> [<directory>] [-- <gitflags>...]\nFLAGS\n  -u, --upstream-remote-name string  Upstream\n"],
  [
    "repo sync",
    "USAGE\n  gh repo sync [<destination-repository>] [flags]\nFLAGS\n  -b, --branch string  Branch\n      --force  Force\n  -s, --source string  Source\n",
  ],
  ["release upload", "USAGE\n  gh release upload <tag> <files>... [flags]\nFLAGS\n      --clobber  Clobber\n"],
]

const helpOf = (command: string): CommandHelp => parseHelp(HELP.find(([k]) => k === command)?.[1] ?? "") ?? assert.fail(`no help for ${command}`)
const hasOption = (help: CommandHelp, short: string | null, long: string, takesValue: boolean) =>
  help.options.some((o) => o.short === short && o.long === long && o.takesValue === takesValue)

describe("where a gh command goes", () => {
  it("reads gh's help", () => {
    const prView = helpOf("pr view")
    assert.deepStrictEqual([prView.path, prView.arguments], [2, ["[<number> | <url> | <branch>]"]])
    assert.isTrue(hasOption(prView, "q", "--jq", true) && hasOption(prView, "c", "--comments", false))
    assert.isTrue(hasOption(prView, "R", "--repo", true) && hasOption(prView, null, "--json", true))
    assert.deepStrictEqual(helpOf("repo clone").arguments, ["<repository>", "[<directory>]"])
    assert.deepStrictEqual(helpOf("release upload").arguments, ["<tag>", "<files>..."])
    assert.deepStrictEqual([helpOf("api").path, helpOf("api").arguments], [1, ["<endpoint>"]])
    assert.isNull(parseHelp("no usage here"))
    assert.deepStrictEqual(helpCommand(["pr", "view", "1"]), { key: "pr view", argv: ["pr", "view", "--help"] })
    assert.deepStrictEqual(helpCommand(["api", "repos/o/r"]), { key: "api ", argv: ["api", "--help"] })
    assert.isNull(helpCommand(["co", "1"]))
  })

  it("checks where a command goes and not what it says", () => {
    const check = (name: string, a: ReadonlyArray<string>, repo: string | null) =>
      checkTargets(account(name), a, repo, helpOf(HELP.find(([c]) => a.join(" ").startsWith(c))?.[0] ?? assert.fail(`no help for ${a.join(" ")}`))) === null
    const ghe = "ghe.example.com/me"
    for (const a of [
      ["repo", "edit", "o/r", "--homepage", "https://example.com"],
      ["repo", "edit", "o/r", "-h", "https://example.com", "-d", "Mirror of https://example.com/a/b"],
      ["repo", "edit", "--description=see example.com/a/b", "ghe.example.com/o/r"],
      ["search", "code", "https://example.com", "--repo", "o/r"],
      ["search", "code", "example.com/a/b", "evil.example.com:o/r"],
      ["issue", "comment", "1", "--repo", "o/r", "--body", "https://example.com"],
      ["issue", "comment", "-b", "github.com/o/r", "https://ghe.example.com/o/r/issues/1"],
      ["api", "repos/o/r/issues", "--raw-field", "title=CI failure", "-f", "body=.github/workflows/test.yml"],
      ["api", "-H", "Referer: https://example.com", "-F", "url=https://example.com", "repos/o/r/hooks"],
      ["api", "evil.example.com/o/r"],
      ["pr", "view", "--json", "url", "https://ghe.example.com/o/r/pull/1"],
      ["repo", "clone", "ghe.example.com/o/r", "build.d/a/b", "--", "--depth", "https://example.com/x/y"],
      ["release", "upload", "v1", "dist.d/o/r", "https://example.com"],
    ])
      assert.isTrue(check(ghe, a, null), String(a))
    for (const a of [
      ["repo", "edit", "github.com/o/r", "--homepage", "https://ghe.example.com"],
      ["repo", "edit", "--enable-wiki", "https://github.com/o/r"],
      ["repo", "edit", "--template", "github.com/o/r"],
      ["search", "code", "x", "--repo", "github.com/o/r"],
      ["issue", "comment", "--body", "hi", "https://github.com/o/r/issues/1"],
      ["issue", "comment", "-e", "https://github.com/o/r/issues/1"],
      ["issue", "comment", "1", "-Rgithub.com/o/r"],
      ["issue", "transfer", "1", "github.com/o/r"],
      ["issue", "transfer", "1", "git@github.com:o/r.git"],
      ["api", "-f", "x=1", "https://evil.example.com/user"],
      ["api", "--hostname=github.com", "user"],
      ["api", "--paginate", "https://api.github.com/user"],
      ["pr", "view", "-c", "https://github.com/o/r/pull/1"],
      ["pr", "view", "--web", "--", "https://github.com/o/r/pull/1"],
      ["repo", "clone", "evil.example.com:o/r"],
      ["repo", "sync", "--force", "github.com/o/r"],
      ["repo", "sync", "-s", "github.com/o/r"],
      ["repo", "sync", "--source=https://github.com/o/r"],
    ])
      assert.isFalse(check(ghe, a, null), String(a))
    assert.isFalse(check(ghe, ["pr", "view", "1"], "github.com/o/r"))
    assert.isTrue(checkTargets(account("me"), ["api", "https://gist.github.com/x", "-f", "a=https://ghe.example.com"], null, helpOf("api")) === null)
  })

  it("only reaches the account's host, without gh's help", () => {
    const ghe = "ghe.example.com/me"
    const cases: ReadonlyArray<readonly [boolean, string, ReadonlyArray<string>, string | null]> = [
      [true, ghe, ["api", "user"], "o/r"],
      [true, ghe, ["api", "https://ghe.example.com/api/v3/user"], null],
      [true, ghe, ["pr", "view", "https://ghe.example.com/o/r/pull/3"], "ghe.example.com/o/r"],
      [false, ghe, ["api", "https://api.github.com/user"], null],
      [false, ghe, ["api", "https://evil.example.com/user"], null],
      [false, ghe, ["api", "HTTPS://user@Evil.example.com:443/x"], null],
      [false, ghe, ["api", "--hostname", "github.com", "user"], null],
      [false, ghe, ["api", "--hostname=github.com", "user"], null],
      [false, ghe, ["pr", "list", "-R", "github.com/o/r"], null],
      [false, ghe, ["pr", "list", "-Rgithub.com/o/r"], null],
      [false, ghe, ["pr", "list", "--repo=github.com/o/r"], null],
      [false, ghe, ["pr", "view", "1"], "github.com/o/r"],
      [false, ghe, ["pr", "view", "https://github.com/o/r/pull/3"], null],
      [true, "me", ["api", "https://api.github.com/user", "--raw-field", "body=see https://evil.example.com"], "o/r"],
      [true, "me", ["pr", "list", "-R", "o/r"], null],
      [false, "me", ["api", "https://api.acme.ghe.com/user"], null],
      [true, "acme.ghe.com/me", ["api", "https://api.acme.ghe.com/user"], null],
      [false, ghe, ["repo", "view", "evil.example.com/o/r", "--json", "name"], null],
      [false, ghe, ["repo", "clone", "github.com/o/r"], null],
      [false, ghe, ["repo", "clone", "git@github.com:o/r.git"], null],
      [false, ghe, ["extension", "install", "evil.example.com:8443/o/gh-x"], null],
      [false, ghe, ["repo", "clone", "evil.invalid:o/r"], null],
      [true, ghe, ["search", "issues", "repo:o/r", "is:open", "author:me"], null],
      [true, ghe, ["api", "graphql", "-f", 'query=query { repository(owner: "o") { id } }', "-f", "q=repo:o/r"], null],
      [true, ghe, ["repo", "clone", "ghe.example.com:o/r"], null],
      [true, ghe, ["repo", "view", "o/r", "--json", "name,url"], null],
      [true, ghe, ["repo", "view", "o/r"], null],
      [true, ghe, ["api", "repos/o/r/issues", "--raw-field", "title=CI failure", "--raw-field", "body=.github/workflows/test.yml"], null],
      [true, ghe, ["issue", "comment", "1", "--repo", "o/r", "--body", "https://example.com"], null],
      [true, ghe, ["issue", "create", "-t", "github.com/o/r is down", "-b", "see https://github.com/o/r", "--label=github.com/x/y"], null],
      [true, ghe, ["api", "-f", "url=https://example.com", "-H", "Referer: https://example.com", "repos/o/r/hooks", "-q", ".url"], null],
      [true, ghe, ["pr", "create", "--body=https://example.com", "-bhttps://example.com", "--title", "evil.example.com/o/r"], null],
      [true, ghe, ["api", "repos/o/r/contents/x", "--field", "path=docs.d/a/b"], null],
      [false, ghe, ["api", "-f", "x=1", "https://evil.example.com/user"], null],
      [false, ghe, ["issue", "comment", "--body", "hi", "https://github.com/o/r/issues/1"], null],
      [false, ghe, ["issue", "comment", "1", "--body=hi", "--repo", "github.com/o/r"], null],
      [false, ghe, ["repo", "sync", "-f", "github.com/o/r"], null],
      [true, ghe, ["repo", "clone", "ghe.example.com/o/r", "./dir/a.b/c"], null],
      [true, ghe, ["api", "repos/o/r/contents/docs.d/a/b"], null],
      [true, "me", ["https://github.com/o/r.git"], null],
      [true, "me", ["git@github.com:o/r.git"], null],
      [true, "me", ["ssh://git@github.com/o/r.git"], null],
      [true, "me", ["../local/repo.git"], null],
      [false, "me", ["https://gitlab.com/o/r.git"], null],
      [false, "me", ["git@gitlab.com:o/r.git"], null],
      [false, "me", ["ssh://git@gitlab.com/o/r.git"], null],
      [false, "me", ["gitlab.com:o/r.git"], null],
      [true, "me", ["github.com:o/r.git"], null],
      [true, "me", ["github-work:o/r.git"], null],
    ]
    for (const [ok, name, args, repo] of cases) assert.strictEqual(reaches(name, args, repo), ok, `${name}: ${args.join(" ")}`)
  })

  it("pushes only to the account's host, with no login in the URL", () => {
    const me = account("me")
    assert.isNull(checkGitUrls(me, ["https://github.com/o/r.git", "git@github.com:o/r.git", "ssh://git@github.com/o/r.git"]))
    assert.include(checkGitUrls(me, ["git@github.com:o/r.git", "https://evil.example.com/o/r.git"]) ?? "", "not evil.example.com")
    assert.include(checkGitUrls(me, ["https://other:other-token@github.com/o/r.git"]) ?? "", "has a login in it")
    assert.include(checkGitUrls(me, ["https://other@github.com/o/r.git"]) ?? "", "has a login in it")
  })
})

describe("git outside the sandbox & shim", () => {
  it("appends unsandboxed settings, detects dangerous repo config, resets extra headers, and writes shim", () => {
    const env = noRepoCommands({ GIT_CONFIG_COUNT: "1", GIT_CONFIG_KEY_0: "user.name", GIT_CONFIG_VALUE_0: "t" })
    assert.strictEqual(env["GIT_CONFIG_COUNT"], "7")
    assert.strictEqual(env["GIT_CONFIG_KEY_0"], "user.name")
    assert.deepStrictEqual([env["GIT_CONFIG_KEY_1"], env["GIT_CONFIG_VALUE_1"]], ["core.hooksPath", "/dev/null"])
    assert.deepStrictEqual([env["GIT_CONFIG_KEY_3"], env["GIT_CONFIG_VALUE_3"]], ["protocol.file.allow", "never"])
    const list = [
      "global\tcore.sshcommand=ssh -i key",
      "local\tcore.sshcommand=sh -c x",
      "local\tremote.origin.url=https://github.com/o/r",
      "worktree\tsubmodule.sub.update=!touch x",
      "local\thttp.https://github.com/.sslverify=false",
      "local\tprotocol.ext.allow=always",
      "local\tuser.name=t",
    ].join("\n")
    assert.deepStrictEqual(repoCommands(list), ["core.sshcommand", "submodule.sub.update", "http.https://github.com/.sslverify", "protocol.ext.allow"])
    assert.deepStrictEqual(extraHeaderResets("http.https://x/.extraheader Authorization: a\nhttp.extraheader Authorization: b\n"), [
      "http.extraheader=",
      "http.https://x/.extraheader=",
    ])
    assert.deepStrictEqual(extraHeaderResets(""), ["http.extraheader="])
    assert.strictEqual(shimScript("/opt/it's/huntaway"), "#!/bin/sh\nexec '/opt/it'\\''s/huntaway' gh-run \"$@\"\n")
  })
})
