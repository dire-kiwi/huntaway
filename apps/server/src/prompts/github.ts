import { GH_SERVER } from "./servers.ts"

export const githubNote = (account: string | null): string =>
  `\n\nFor GitHub (pull requests, issues, CI runs, the API), use the \`${GH_SERVER}\` MCP server's tools (mcp__${GH_SERVER}__pr_view, ` +
  `pr_create, pr_checks and so on; mcp__${GH_SERVER}__gh runs any other gh command) rather than the gh CLI in Bash, which is ` +
  `blocked here. They run gh outside the sandbox${account !== null ? ` as the GitHub account ${account}` : ""}.`

export const codexGithubNote = (account: string | null, acp = false): string => {
  const n = GH_SERVER
  const as = account !== null ? ` as the GitHub account ${account}` : ""
  const other = account !== null ? " or would act as another account" : ""
  return (
    `\n\nFor GitHub, use the \`${n}\` MCP server's tools (e.g. \`${n}.pr_view\`, \`${n}.pr_diff\`), which run gh with ` +
    `the user's login${as}: don't run \`gh\` in your shell, which may not reach GitHub${other}` +
    (acp ? "." : ", and the codex_apps GitHub tools may not have access to this repository.")
  )
}
