import type { StartFrom } from "@huntaway/contracts"
import { askAndFinish } from "./askAndFinish.ts"
import { boardTools } from "./boardTools.ts"
import { setNote } from "./setNote.ts"
import type { SetBrief } from "./setNote.ts"

export interface Github {
  readonly remote: string
  readonly repo: string
}

export interface CodeTaskFacts {
  readonly key: string
  readonly number: number
  readonly title: string
  readonly project: { readonly name: string; readonly repo_path: string; readonly base_branch: string | null } | null
  readonly pullRequests: boolean
  readonly worktree_path: string | null
  readonly branch: string | null
  readonly base_branch: string | null
  readonly start_from: StartFrom | null
  readonly merges_into: string | null
  readonly github_stack: number | null
  readonly target: { readonly number: number; readonly title: string; readonly branch: string | null } | null
  readonly github: Github | null
  readonly ghTools: boolean
  readonly boardPr: boolean
  readonly stack?: StackLevel | null | undefined
  readonly set?: SetBrief | null | undefined
}

export interface StackLevel {
  readonly title: string
  readonly level: number
  readonly levels: number
  readonly thread: string
}

export const stackNote = (st: StackLevel): string =>
  `\n\nThis task is level ${st.level} of ${st.levels} of a stack ("${st.title}"), whose own thread, ${st.thread}, manages the ` +
  "stack as a whole. Refer any stack management to it: restacking or rebasing this branch onto the level below, rebasing " +
  "or pushing other levels' branches, changing pull requests' bases or GitHub's stack, or getting the levels to agree. " +
  `Ask it with \`send_to_task\` (task ${st.thread}), saying what you need and why, rather than doing it yourself or ` +
  "coordinating with the other levels' agents, and carry on with this level's own work on this branch meanwhile. If the " +
  "board itself asks you to restack this branch, do what it asks."

export const codeTask = (t: CodeTaskFacts): string => {
  const p = t.project
  const key = t.key
  const prs = t.pullRequests
  const gh = prs ? t.github : null
  let s = `You are an agent working on task ${key}-${t.number} ("${t.title}") on the Huntaway board.`
  if (p !== null) s += ` Project: ${p.name} (repository ${p.repo_path}).`
  if (t.worktree_path !== null && t.branch !== null) {
    s +=
      `\n\nYou are in a dedicated git worktree at ${t.worktree_path} on branch \`${t.branch}\`${t.base_branch !== null ? ` (branched from \`${t.base_branch}\`)` : ""}. Make all changes here. ` +
      "When you complete a meaningful unit of work, commit it to this branch with a clear message. " +
      `Do not ${gh !== null && !t.boardPr ? "merge or switch branches" : "push, merge, or switch branches"} unless asked.`
  }
  const sf = t.start_from
  if (sf !== null && (sf.type === "task" || sf.type === "pull_request") && t.base_branch !== null && t.branch !== null) {
    const on = sf.type === "task" ? "another task" : "a pull request"
    s +=
      ` This task starts from ${on}: \`${t.base_branch}\` is that ${sf.type === "task" ? "task" : "pull request"}'s branch, so your work is compared with it and your pull request ` +
      "targets it, and its own changes aren't yours to review or redo." +
      (sf.type === "task" && t.merges_into === null
        ? t.github_stack !== null
          ? " It lands after that task, on its own, and your pull request is in a stack on GitHub with that task's (GitHub's stacked " +
            "pull requests): once that task is merged, GitHub rebases this branch's own commits onto where that went, force-pushes " +
            "the branch and changes your pull request's base, and the board brings the branch here up to date with that. So don't " +
            "merge this task into that task's branch, and don't change your pull request's base (GitHub refuses to, for one in a " +
            "stack). Commit and push your work as usual."
          : " It lands after that task, on its own: once that task is merged, the board rebases this branch's own commits onto where " +
            "that went, force-pushes the branch (with a lease) and changes your pull request's base, so don't merge this task into that " +
            "task's branch. Commit and push your work as usual, and open your pull request on that task's branch: once both are open " +
            "on GitHub, the board links them into a stack there (GitHub's stacked pull requests) if it can."
        : "")
  }
  const target = t.target
  if (target !== null) {
    const them = `${key}-${target.number}`
    const br = target.branch !== null ? `\`${target.branch}\`` : `${them}'s branch`
    const open = target.branch !== null ? (t.ghTools ? `pr_create with base \`${target.branch}\`` : `\`gh pr create --base ${target.branch}\``) : null
    s +=
      `\n\nThis task merges into ${them} ("${target.title}"): its work goes onto ${them}'s branch ${br} rather than the project's base branch, ` +
      `and reaches the base branch with ${them}'s merge. ` +
      (prs ? `Your pull request targets ${br}${open !== null ? ` (e.g. ${open})` : ""}. ` : "") +
      `${them}'s own changes aren't yours to review or redo.`
  }
  if (gh !== null && t.branch !== null && t.boardPr) {
    s +=
      `\n\nThe repository is on GitHub (${gh.repo}). The board pushes this task's branch and opens its pull request once your work is done, ` +
      "so commit everything, but don't push the branch or open a pull request yourself, even if the project's own instructions (e.g. " +
      "in CLAUDE.md) say to. Once it has one, the board pushes your new commits to it too."
  } else if (gh !== null && t.branch !== null) {
    const br = t.branch
    const base0 = t.base_branch ?? p?.base_branch ?? null
    const base = base0 !== null && base0 !== "" ? base0 : null
    const repo = gh.repo
    const open = t.ghTools
      ? `the gh tools' pr_create with repo \`${repo}\`, head \`${br}\`${base !== null ? ` and base \`${base}\`` : ""}`
      : `\`gh pr create --repo ${repo} --head ${br}${base !== null ? ` --base ${base}` : ""}\`, or the gh tools' git_push and pr_create with the same repo, ` +
        "head and base"
    s +=
      `\n\nThe repository is on GitHub (${repo}), so before you finish, open a pull request for this task's work ` +
      "unless the project's own instructions (e.g. in CLAUDE.md) say otherwise:\n" +
      "1. Commit everything.\n" +
      `2. Push the branch: \`git push -u ${gh.remote} ${br}\`${t.ghTools ? ", or the gh tools' git_push if that fails" : ""}.\n` +
      `3. Open the pull request${base !== null ? ` into \`${base}\`` : ""} in ${repo} (${open}), with a title and a body that say what changed and how to ` +
      "try it.\n" +
      "If the branch has a pull request already, push to it instead. Put the pull request's link in your summary. " +
      "A task with no changes on its branch doesn't need one."
  } else if (!prs && t.branch !== null) {
    s +=
      "\n\nThis project's settings turn off pull requests for its tasks, so don't push this task's branch or open a " +
      "pull request for it unless the user asks, even if the project's own instructions (e.g. in CLAUDE.md) say to."
  }
  if (t.stack != null) s += stackNote(t.stack)
  if (t.set != null) s += setNote(t.set)
  s += `\n\n${boardTools}\n\n${askAndFinish("what you did")} You may create follow-up tasks with \`create_task\`.`
  return s
}
