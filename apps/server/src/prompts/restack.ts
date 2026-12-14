export interface RestackFacts {
  readonly them: string
  readonly onto: string
  readonly branch: string
  readonly conflict: string
  readonly startRef: string
  readonly githubStack: boolean
}

export const restack = (t: RestackFacts): string =>
  `${t.them}, which this task lands after, was merged, so this task now goes to \`${t.onto}\`. The board couldn't restack its ` +
  `branch \`${t.branch}\` onto \`${t.onto}\` itself: ${t.conflict}. Do it yourself: fetch, rebase this task's own commits onto ` +
  `\`${t.onto}\` (as it is on the remote), without ${t.them}'s (\`git rebase --onto <${t.onto}> ${t.startRef}\`: \`${t.startRef}\` ` +
  `is where this task's own work starts), resolve any conflicts, check the work, then push the branch with ` +
  `\`git push --force-with-lease\`. ${
    t.githubStack
      ? "Its pull request is in a stack on GitHub, which changes its base itself (and refuses to have it changed)."
      : `If it has a pull request, change its base to \`${t.onto}\`.`
  } Don't merge it.`
