import { Effect, Schema } from "effect"
import type { Task } from "@huntaway/contracts"
import { forMode } from "@huntaway/shared"
import type { Rules } from "@huntaway/shared"
import type { LaunchSpec } from "../AgentDriver.ts"
import {
  BROWSER_SERVER,
  DESKTOP_SERVER,
  desktopDisallowed,
  GH_SERVER,
  GH_WRITES,
  SETTINGS_SERVER,
  SPACES_SERVER,
  spacesDisallowed,
  toolPrefix,
} from "../claude/access.ts"
import { activeServed, baseLaunchEnv, boardServers, mcpRun, userInput } from "../claude/launch.ts"
import type { CommonLaunchInput } from "../claude/launch.ts"
import { boardTools } from "./requests.ts"
import { codexPolicy } from "./servers.ts"
import { defaultSpec, policy } from "./spec.ts"
import type { CodexSpec } from "./spec.ts"

export const REVIEW_SANDBOX_NOTE =
  "\n\nYour sandbox can't change the work: its files are read-only. You can write to the temp directories (/tmp), " +
  "package caches and the working directory's git-ignored directories, such as build output, so you can build it " +
  "and run its tests to check what you find. If a build needs to write anywhere else in the working directory, " +
  "point it at /tmp instead (e.g. `CARGO_TARGET_DIR`)."

export class LaunchRefused extends Schema.TaggedError<LaunchRefused, { readonly brand: unique symbol }>()("LaunchRefused", {
  reason: Schema.String,
}) {
  override get message() {
    return this.reason
  }
}

export interface CodexLaunchInput extends CommonLaunchInput {
  readonly task: Pick<Task, "id" | "kind" | "session_id"> & { readonly task_type?: Task["task_type"] }
  readonly codexBin: string
  readonly rules: Rules | null
  readonly gitDir: string | null
  readonly cacheDirs: ReadonlyArray<string>
  readonly workDirs?: ReadonlyArray<string> | undefined
  readonly documentsDir: string | null
  readonly reviewFilesystem: Readonly<Record<string, "read" | "write">> | null
  readonly sessionBoardTools: boolean
  readonly revertBeforeTurn: string | null
  readonly configOverrides: ReadonlyArray<string>
}

export interface CodexLaunch {
  readonly spec: LaunchSpec
  readonly codex: CodexSpec
  readonly boardTools: boolean
}

export const codexLaunch = (input: CodexLaunchInput): Effect.Effect<CodexLaunch, LaunchRefused> =>
  Effect.gen(function* () {
    const { task, tools } = input
    if (input.exe === null) return yield* new LaunchRefused({ reason: "this server wasn't started by its launcher (bin/huntaway), so it can't run Codex" })
    const review = task.kind === "review"
    const takesInput = input.kind !== "compact"
    const prompt = takesInput ? `${yield* userInput(input.promptId, input.prompt)}\n` : input.prompt
    const rules = input.rules === null ? null : forMode(input.rules, input.permissionMode)
    const decided = codexPolicy(rules, policy(input.permissionMode, review))
    if ("refused" in decided) return yield* new LaunchRefused({ reason: decided.refused })
    const [approvalPolicy, approvalsReviewer, sandbox] = decided.policy
    const servers = activeServed(tools, input.served, takesInput && !review && task.task_type === "assistant")
    const ownGh = Object.hasOwn(tools.mcp_servers, GH_SERVER)
    const disabled: Record<string, ReadonlyArray<string>> = {}
    if (review && !ownGh) disabled[GH_SERVER] = GH_WRITES
    const desktopOff = desktopDisallowed(review)
    if (servers.desktop && desktopOff.length > 0) disabled[DESKTOP_SERVER] = desktopOff
    const spacesOff = spacesDisallowed(review)
    if (servers.spaces === true && spacesOff.length > 0) disabled[SPACES_SERVER] = spacesOff
    const filesystem = review && sandbox === "read-only" && input.reviewFilesystem !== null ? input.reviewFilesystem : {}
    const instructions = Object.keys(filesystem).length > 0 ? input.systemPrompt + REVIEW_SANDBOX_NOTE : input.systemPrompt
    const writable = [
      ...(input.gitDir === null ? [] : [input.gitDir]),
      ...(input.workDirs ?? []),
      ...input.cacheDirs,
      ...(input.documentsDir === null ? [] : [input.documentsDir]),
      ...(input.tmp === null ? [] : [input.tmp]),
    ]
    const fresh = task.session_id === null
    const dynamic = fresh ? takesInput : input.sessionBoardTools
    const given = fresh && takesInput ? boardTools(input.mcp.manifest) : null
    const codex: CodexSpec = {
      ...defaultSpec({
        cwd: input.cwd,
        thread_id: task.session_id,
        model: input.model,
        effort: input.effort,
        approval_policy: approvalPolicy,
        approvals_reviewer: approvalsReviewer,
        sandbox,
        plan: input.permissionMode === "plan",
        compact: input.kind === "compact",
        developer_instructions: instructions,
        input: takesInput,
        writable_roots: writable,
        filesystem,
        skills_dir: tools.skills_dir === null ? null : `${tools.skills_dir}/.claude/skills`,
        approved_mcp_servers: [
          ...Object.keys(tools.mcp_servers).filter((n) => tools.allowed.includes(toolPrefix(n))),
          ...(servers.plugins ?? []).filter((p) => p.preApproved).map((p) => p.name),
          ...(servers.browser === true ? [BROWSER_SERVER] : []),
          // HE-164: the assistant's dedicated settings server (risky writes ask via Huntaway's own approval cards).
          ...(servers.settings === true ? [SETTINGS_SERVER] : []),
        ],
        disabled_mcp_tools: disabled,
        review_waits: approvalsReviewer === "auto_review" && !dynamic,
        requests_on_output: takesInput,
        board_tools: given,
      }),
      ...(input.revertBeforeTurn === null ? {} : { revert_before_turn: input.revertBeforeTurn }),
      ...(rules === null ? {} : { approval_rules: rules }),
      ...(input.configOverrides.length > 0 ? { config_overrides: input.configOverrides } : {}),
    }
    const inProcess = dynamic && given === null
    const env = baseLaunchEnv(input.tmp, task.id, input.configDir, input.home, "CODEX_HOME", [["HUNTAWAY_CODEX_BIN", input.codexBin]])
    return {
      spec: {
        program: input.exe,
        args: ["codex-run", `${input.runDir}/codex.json`],
        env,
        cwd: input.cwd,
        configDir: input.configDir,
        prompt,
        input: takesInput,
        promptId: null,
        systemPrompt: null,
        mcpServers: boardServers(input, servers, inProcess, true),
        mcpRun: mcpRun({ cwd: input.cwd, github_account: input.githubAccount, review, in_process: inProcess, desktop: servers.desktop }, servers, task),
        codex,
      },
      codex,
      boardTools: given !== null,
    }
  })
