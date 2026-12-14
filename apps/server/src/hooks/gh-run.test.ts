import { afterAll, assert, describe, it } from "vite-plus/test"
import { spawnSync } from "node:child_process"
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { fileURLToPath } from "node:url"
import { FAKE_GH } from "@huntaway/testing"

const BIN = fileURLToPath(new URL("../../bin/huntaway", import.meta.url))
const dirs: Array<string> = []
afterAll(() => {
  for (const d of dirs) rmSync(d, { recursive: true, force: true })
})

const fakeGitHub = () => {
  const dir = mkdtempSync(join(tmpdir(), "huntaway-gh-run-"))
  dirs.push(dir)
  const state = join(dir, "github.json")
  const accounts = [
    { host: "github.com", login: "me", token: "tok-me" },
    { host: "github.com", login: "other", token: "tok-other", active: true },
  ]
  writeFileSync(
    state,
    JSON.stringify({ accounts, repos: { "o/r": { pulls: [{ number: 1, title: "The change", body: "", state: "OPEN", head: "x", base: "main" }] } } }),
  )
  const gh = join(dir, "gh")
  writeFileSync(gh, `#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE='${state}' exec '${FAKE_GH}' "$@"\n`)
  chmodSync(gh, 0o755)
  return { gh, state, root: join(dir, "gh-account") }
}

interface Call {
  readonly args: ReadonlyArray<string>
  readonly as: string | null
  readonly envToken: boolean
  readonly configDir: string | null
}
const callsOf = (state: string): ReadonlyArray<Call> => {
  const p: { readonly calls?: ReadonlyArray<Call> } = JSON.parse(readFileSync(state, "utf8"))
  return p.calls ?? []
}
const ghRun = (fake: ReturnType<typeof fakeGitHub>, account: string | null, args: ReadonlyArray<string>) =>
  spawnSync(BIN, ["gh-run", ...args], {
    encoding: "utf8",
    env: {
      ...process.env,
      ...(account === null ? {} : { HUNTAWAY_GH_ACCOUNT: account }),
      HUNTAWAY_GH_BIN: fake.gh,
      HUNTAWAY_GH_CONFIG_ROOT: fake.root,
      GH_TOKEN: "ambient",
    },
  })

describe("gh-run", () => {
  it("runs gh as the account with an ephemeral config dir, forwards exit code, and enforces refusals", () => {
    const fake = fakeGitHub()
    const refusals: ReadonlyArray<readonly [string | null, ReadonlyArray<string>, string]> = [
      ["me", ["auth", "token"], "gh auth isn't available to agents"],
      ["me", ["extension", "install", "o/gh-x"], "gh extension isn't available to agents"],
      ["me", ["api", "https://evil.example.com/user"], "only reach github.com: not evil.example.com"],
      ["me", ["pr", "list", "-R", "ghe.example.com/o/r"], "not ghe.example.com"],
      [null, ["pr", "list"], "HUNTAWAY_GH_ACCOUNT isn't set"],
      ["nobody", ["pr", "list", "--repo", "o/r"], "the GitHub account nobody isn't signed in to gh on this host"],
    ]
    for (const [acct, args, why] of refusals) {
      const res = ghRun(fake, acct, args)
      assert.strictEqual(res.status, 1, args.join(" "))
      assert.include(res.stderr, why, args.join(" "))
    }
    assert.isTrue(callsOf(fake.state).every((c) => c.args.includes("--help") || c.args[0] === "auth"))
    assert.isFalse(callsOf(fake.state).some((c) => c.args[0] === "pr" && !c.args.includes("--help")))

    const out = ghRun(fake, "me", ["pr", "view", "1", "--repo", "o/r", "--json", "title"])
    assert.strictEqual(out.status, 0, out.stderr)
    assert.include(out.stdout, '"title": "The change"')
    const view = callsOf(fake.state).find((c) => c.args[0] === "pr" && !c.args.includes("--help"))
    assert.deepStrictEqual(
      [view?.as, view?.envToken, view?.configDir?.startsWith(fake.root), existsSync(view?.configDir ?? "/nonexistent")],
      ["me", false, true, false],
    )
    const fail = ghRun(fake, "me", ["pr", "view", "99", "--repo", "o/r"])
    assert.strictEqual(fail.status, 1)
    assert.include(fail.stderr, "Could not resolve to a PullRequest with the number of 99")
  })
})
