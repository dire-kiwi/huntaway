import { asciiLower } from "./misc.ts"

export const ACCOUNT_ENV = "HUNTAWAY_GH_ACCOUNT"
export const GH_BIN_ENV = "HUNTAWAY_GH_BIN"
export const GH_CONFIG_ROOT_ENV = "HUNTAWAY_GH_CONFIG_ROOT"
export const GIT_TOKEN_ENV = "HUNTAWAY_GH_GIT_TOKEN"
export const TOKEN_VARS: ReadonlyArray<string> = ["GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"]
export const GH_FIXED_ENV: Readonly<Record<string, string>> = {
  GH_PROMPT_DISABLED: "1",
  GH_PAGER: "cat",
  GH_NO_UPDATE_NOTIFIER: "1",
  NO_COLOR: "1",
  GIT_TERMINAL_PROMPT: "0",
}
export const STALE_CONFIG_MS = 24 * 3600 * 1000
export const HELP_ENV: Readonly<Record<string, string>> = { GH_NO_UPDATE_NOTIFIER: "1", NO_COLOR: "1" }

export interface GhAccount {
  readonly host: string
  readonly login: string
}

interface HelpOption {
  readonly short: string | null
  readonly long: string
  readonly takesValue: boolean
}

export interface CommandHelp {
  readonly path: number
  readonly options: ReadonlyArray<HelpOption>
  readonly arguments: ReadonlyArray<string>
}

export const urlHost = (given: string): string | null => {
  const s = asciiLower(given.trim())
  const i = s.indexOf("://")
  if (i < 1 || !/^[a-z0-9+.-]+$/i.test(s.slice(0, i))) return null
  const authority = s.slice(i + 3).split(/[/?#]/)[0] ?? ""
  return (authority.split("@").at(-1) ?? "").split(":")[0] ?? ""
}

const repoHost = (r: string): string | null => {
  const parts = r.trim().split("/")
  return parts.length === 3 ? (parts[0] ?? null) : urlHost(r)
}

const TARGET_OPTIONS = new Set(["--hostname", "--repo", "--source", "--branch-repo"])
const startsWithAny = (s: string, cs: string) => s.length > 0 && cs.includes(s[0] ?? "")
const wordsOf = (s: string) => s.split(/\s+/).filter(Boolean)

export const parseHelp = (help: string): CommandHelp | null => {
  const lines = help.split("\n")
  const at = lines.findIndex((l) => l.trim() === "USAGE")
  const line = at >= 0 ? (lines[at + 1] ?? "").trim() : ""
  if (!line.startsWith("gh ")) return null
  const words = wordsOf(line.slice(3))
  let path = 0
  while (path < words.length && !startsWithAny(words[path] ?? "", "<[{")) path++
  const args: Array<string> = []
  let group = ""
  let depth = 0
  for (const c of `${words.slice(path).join(" ")} `) {
    if ("[{<".includes(c)) depth++
    else if ("]}>".includes(c)) depth--
    if (c === " " && depth === 0) {
      if (group === "[flags]" || group.startsWith("[--") || group === "--") break
      if (group !== "") args.push(group)
      group = ""
    } else group += c
  }
  const options: Array<HelpOption> = []
  for (const raw of lines) {
    const l = raw.trimStart()
    if (!l.startsWith("-")) continue
    const ws = wordsOf(l.split("  ")[0] ?? "")
    const names: Array<string> = []
    for (const w of ws) {
      const n = w.replace(/,+$/, "")
      if (!n.startsWith("-")) break
      names.push(n)
    }
    const long = names.find((n) => n.startsWith("--"))
    if (long === undefined) continue
    const s = names.find((n) => !n.startsWith("--"))
    options.push({ short: s !== undefined && s.length >= 2 ? s.charAt(1) : null, long, takesValue: ws.length > names.length })
  }
  return { path, options, arguments: args }
}

const positionalHost = (arg: string): string | null => {
  if (startsWithAny(arg, "-./~") || /\s/.test(arg)) return null
  const colon = arg.indexOf(":")
  if (colon >= 0 && !arg.slice(0, colon).includes("/")) {
    const userHost = arg.slice(0, colon)
    const at = userHost.lastIndexOf("@")
    const [user, host] = at >= 0 ? [userHost.slice(0, at), userHost.slice(at + 1)] : [null, userHost]
    return host.length > 0 && /^[A-Za-z0-9.-]+$/.test(host) && (user !== null || host.includes(".")) ? asciiLower(host) : null
  }
  const parts = arg.split("/")
  const host = parts[0] ?? ""
  return /^[A-Za-z0-9.\-:]*$/.test(host) && parts.length >= 3 && parts[1] !== "" && parts[2] !== "" && (host.includes(".") || host.includes(":"))
    ? asciiLower(host.split(":")[0] ?? "")
    : null
}

const helpTargets = (help: CommandHelp, args: ReadonlyArray<string>): Array<string> => {
  const hosts: Array<string> = []
  const targetOption = (long: string, value: string) => {
    if (long === "--hostname") hosts.push(asciiLower(value.trim()))
    else if (TARGET_OPTIONS.has(long)) {
      const h = repoHost(value)
      if (h !== null) hosts.push(h)
    }
  }
  let i = 0
  let dashes = false
  const positional: Array<string> = []
  while (i < args.length) {
    const a = args[i++] ?? ""
    if (dashes || !a.startsWith("-") || a === "-") positional.push(a)
    else if (a === "--") dashes = true
    else if (a.startsWith("--")) {
      const long = a.slice(2)
      const eq = long.indexOf("=")
      const [name, attached] = eq >= 0 ? [`--${long.slice(0, eq)}`, long.slice(eq + 1)] : [a, null]
      const takes = help.options.some((o) => o.long === name && o.takesValue)
      const value = attached ?? (takes ? (args[i++] ?? null) : null)
      if (value !== null) targetOption(name, value)
    } else {
      let at = 1
      for (const c of a.slice(1)) {
        const opt = help.options.find((o) => o.short === c)
        at += c.length
        if (opt === undefined || !opt.takesValue) continue
        const rest = a.slice(at)
        const value = rest === "" ? (args[i++] ?? null) : rest.startsWith("=") ? rest.slice(1) : rest
        if (value !== null) targetOption(opt.long, value)
        break
      }
    }
  }
  const last = help.arguments.at(-1)
  positional.slice(help.path).forEach((a, idx) => {
    const g = help.arguments[idx] ?? (last?.endsWith("...") ? last : undefined)
    if (g === undefined) return
    const argument = asciiLower(g)
    const repository = argument.includes("repo")
    if (repository || argument.includes("url") || argument.includes("endpoint")) {
      const h = urlHost(a) ?? (repository ? positionalHost(a) : null)
      if (h !== null) hosts.push(h)
    }
  })
  return hosts
}

const GH_COMMANDS = new Set(
  "agent-task api attestation auth browse cache codespace cs discussion extension ext gist gpg-key issue label org pr project release repo ruleset run search secret ssh-key status variable workflow".split(
    " ",
  ),
)

export const helpCommand = (args: ReadonlyArray<string>): { readonly key: string; readonly argv: ReadonlyArray<string> } | null => {
  const command = args[0]
  if (command === undefined || !GH_COMMANDS.has(command)) return null
  const second = args[1]
  const sub = second !== undefined && /^[a-z-]+$/.test(second) ? second : null
  return { key: `${command} ${sub ?? ""}`, argv: [command, ...(sub === null ? [] : [sub]), "--help"] }
}

const CONTENT_OPTIONS = new Set(
  "--body --body-file --title --field --raw-field --header --jq --template --input --notes --notes-file --subject --search --label --add-label --remove-label".split(
    " ",
  ),
)

const contentOption = (arg: string, api: boolean): number | null => {
  if (arg.startsWith("--")) {
    const eq = arg.indexOf("=")
    return CONTENT_OPTIONS.has(eq >= 0 ? arg.slice(0, eq) : arg) ? (eq >= 0 ? 1 : 2) : null
  }
  if (!arg.startsWith("-") || arg.length < 2) return null
  const letter = arg.charAt(1)
  return "btqF".includes(letter) || (api && "fH".includes(letter)) ? (Array.from(arg).length === 2 ? 2 : 1) : null
}

const fallbackTargets = (args: ReadonlyArray<string>): Array<string> => {
  const hosts: Array<string> = []
  const api = args[0] === "api"
  for (let i = 0; i < args.length;) {
    const a = args[i] ?? ""
    const taken = contentOption(a, api)
    if (taken !== null) {
      i += taken
      continue
    }
    const value = (flag: string): string | null => {
      if (!a.startsWith(flag)) return null
      const v = a.slice(flag.length)
      return v === "" ? (args[i + 1] ?? null) : v.startsWith("=") ? v.slice(1) : flag.startsWith("--") ? null : v
    }
    const h = value("--hostname")
    if (h !== null) hosts.push(h)
    else {
      const r = value("--repo") ?? value("-R")
      const found = r !== null ? repoHost(r) : (urlHost(a) ?? positionalHost(a))
      if (found !== null) hosts.push(found)
    }
    i++
  }
  return hosts
}

export const refuse = (all: ReadonlyArray<string>): string | null => {
  let i = 0
  while (i < all.length && ["--help", "-h", "--version"].includes(all[i] ?? "")) i++
  const args = all.slice(i)
  const [first, second] = args
  if (first === undefined) return null
  if (first.startsWith("-")) return `put gh's command first, e.g. ["release", "list", ${JSON.stringify(first)}]`
  if ((first === "alias" || first === "config") && second?.startsWith("-")) return `put the subcommand straight after ${JSON.stringify(first)}`
  const refused =
    first === "auth"
      ? "gh auth"
      : args.some((a) => a.startsWith("--recurse-submodules"))
        ? "--recurse-submodules"
        : ["extension", "extensions", "ext"].includes(first)
          ? "gh extension"
          : first === "alias" && ["set", "import", "delete"].includes(second ?? "")
            ? "changing gh's aliases"
            : first === "config" && ["set", "clear-cache"].includes(second ?? "")
              ? "changing gh's settings"
              : first === "config" && args.slice(1).some((a) => a.includes("oauth_token") || a.startsWith("-h") || a.startsWith("--host"))
                ? "reading a host's gh settings"
                : null
  return refused === null ? null : `${refused} isn't available to agents; ask the user to run it`
}

export const parseAccount = (given: string): GhAccount | null => {
  const s = given.trim()
  const i = s.indexOf("/")
  const [host, login] = i >= 0 ? [s.slice(0, i), s.slice(i + 1)] : ["github.com", s]
  return /^[A-Za-z0-9_][A-Za-z0-9_-]{0,99}$/.test(login) && /^[A-Za-z0-9:][A-Za-z0-9.:-]*$/.test(host) ? { host: asciiLower(host), login } : null
}

export const accountName = (a: GhAccount): string => (a.host === "github.com" ? a.login : `${a.host}/${a.login}`)

const ownsHost = (a: GhAccount, given: string): boolean => {
  const host = asciiLower(given)
  return host === a.host || ["api.", "uploads.", "gist."].some((p) => host === `${p}${a.host}`)
}

export const checkTargets = (a: GhAccount, args: ReadonlyArray<string>, repo: string | null, help: CommandHelp | null): string | null => {
  const rh = repo === null ? null : repoHost(repo)
  const hosts = [...(rh === null ? [] : [rh]), ...(help === null ? fallbackTargets(args) : helpTargets(help, args))]
  const other = hosts.find((h) => !ownsHost(a, h))
  return other === undefined ? null : `this project's GitHub account is ${accountName(a)}, so the gh tools only reach ${a.host}: not ${other}`
}

export const checkGitUrls = (a: GhAccount, urls: ReadonlyArray<string>): string | null => {
  const elsewhere = checkTargets(a, urls, null, null)
  if (elsewhere !== null) return elsewhere
  for (const url of urls) {
    const rest = /^https?:\/\/([^/?#]+)/i.exec(url.trim())?.[1]
    if (rest?.includes("@")) {
      return `the remote URL has a login in it, which git would use instead of the GitHub account ${accountName(a)}: remove it from the remote's URL`
    }
  }
  return null
}

export const gitCredentialConfig = (a: GhAccount): ReadonlyArray<string> => {
  const key = `credential.https://${a.host}.helper`
  return [`${key}=`, `${key}=!f() { test "$1" = get && echo username=x-access-token && echo "password=$${GIT_TOKEN_ENV}"; }; f`]
}

export const dashC = (settings: ReadonlyArray<string>): ReadonlyArray<string> => settings.flatMap((s) => ["-c", s])

export const withGitConfig = (env: Readonly<Record<string, string | undefined>>, settings: ReadonlyArray<string>): Record<string, string | undefined> => {
  const out: Record<string, string | undefined> = { ...env }
  let n = Number(env["GIT_CONFIG_COUNT"]) || 0
  for (const s of settings) {
    const eq = s.indexOf("=")
    out[`GIT_CONFIG_KEY_${n}`] = eq < 0 ? s : s.slice(0, eq)
    out[`GIT_CONFIG_VALUE_${n}`] = eq < 0 ? "" : s.slice(eq + 1)
    n++
  }
  out["GIT_CONFIG_COUNT"] = String(n)
  return out
}

export const UNSANDBOXED_GIT: ReadonlyArray<string> = [
  "core.hooksPath=/dev/null",
  "core.fsmonitor=false",
  "protocol.file.allow=never",
  "submodule.recurse=false",
  "push.recurseSubmodules=no",
  "fetch.recurseSubmodules=false",
]

export const noRepoCommands = (env: Readonly<Record<string, string | undefined>>): Record<string, string | undefined> => withGitConfig(env, UNSANDBOXED_GIT)

const REPO_COMMANDS =
  /^(core\.(sshcommand|gitproxy|askpass|alternaterefscommand)|credential\..*helper|remote\..*\.(receivepack|uploadpack|proxy|vcs)|http\..*(proxy|sslverify|sslcainfo|sslcapath)|protocol\.(.*\.)?allow|filter\..*\.(clean|smudge|process)|diff\.(.*\.textconv|external)|submodule\..*\.update|gpg\.(.*\.)?program|gpg\.ssh\.defaultkeycommand)$/

export const repoCommands = (configList: string): ReadonlyArray<string> => {
  const keys = new Set<string>()
  for (const line of configList.split("\n")) {
    const tab = line.indexOf("\t")
    const scope = line.slice(0, tab)
    const kv = line.slice(tab + 1)
    const eq = kv.indexOf("=")
    const key = kv.slice(0, eq < 0 ? kv.length : eq).toLowerCase()
    if ((scope === "local" || scope === "worktree") && REPO_COMMANDS.test(key)) keys.add(key)
  }
  return [...keys]
}

export const repoCommandsRefusal = (set: ReadonlyArray<string>): string | null =>
  set.length === 0
    ? null
    : `the repository's own git config sets ${set.join(", ")}, which can run a command or send git's traffic elsewhere, and these tools run git outside your sandbox, so they won't run there: unset ${set.length === 1 ? "it" : "them"} (git config --unset), or set ${set.length === 1 ? "it" : "them"} in the user's own config if they're the user's`

export const extraHeaderResets = (configured: string): ReadonlyArray<string> => {
  const keys = configured
    .split("\n")
    .map((l) => l.split(" ")[0] ?? "")
    .filter(Boolean)
  return [...new Set([...keys, "http.extraheader"])].toSorted().map((k) => `${k}=`)
}

export const hostsYml = (a: GhAccount, token: string): string => {
  const [host, login, tok] = [JSON.stringify(a.host), JSON.stringify(a.login), JSON.stringify(token)]
  return `${host}:\n    users:\n        ${login}:\n            oauth_token: ${tok}\n    oauth_token: ${tok}\n    user: ${login}\n    git_protocol: https\n`
}

export const withoutTokens: Readonly<Record<string, undefined>> = Object.fromEntries(TOKEN_VARS.map((v) => [v, undefined]))

export const accountEnv = (a: GhAccount, configDir: string, linux: boolean): Record<string, string | undefined> => ({
  ...withoutTokens,
  GH_REPO: undefined,
  GH_CONFIG_DIR: configDir,
  GH_HOST: a.host,
  ...(linux ? { DBUS_SESSION_BUS_ADDRESS: "disabled:" } : {}),
})

export const tokenArgs = (a: GhAccount): ReadonlyArray<string> => ["auth", "token", `--hostname=${a.host}`, `--user=${a.login}`]

export const notSignedIn = (a: GhAccount, stderr: string): string =>
  `the GitHub account ${accountName(a)} isn't signed in to gh on this host (${stderr.trim()}). Sign in to it with \`gh auth login${
    a.host === "github.com" ? "" : ` --hostname ${a.host}`
  }\`, or pick another account in the profile's or project's settings.`

export const shimScript = (exe: string): string => `#!/bin/sh\nexec '${exe.replaceAll("'", "'\\''")}' gh-run "$@"\n`
