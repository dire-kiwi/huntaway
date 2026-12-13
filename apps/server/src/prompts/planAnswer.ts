export const keepPlanningNote = (feedback: string | null): string =>
  feedback !== null
    ? `The user wants you to keep planning rather than start on this plan. Their feedback:\n\n${feedback}`
    : "The user wants you to keep planning rather than start on this plan."

export const planApprovedLate = "Your plan is approved: go ahead and implement it."

export const keepPlanningLate = (feedback: string | null): string =>
  feedback !== null ? `Keep planning: don't start on the plan yet.\n\n${feedback}` : "Keep planning: don't start on the plan yet."

export const lateAnswers = (answered: ReadonlyArray<{ readonly question: string; readonly answers: ReadonlyArray<string> }>): string => {
  const lines = answered.map(({ question, answers }) => (answers.length > 0 ? `- ${question}\n  ${answers.join(", ")}` : `- ${question}\n  (no answer)`))
  const what = lines.length === 1 ? "answer to the question" : "answers to the questions"
  return `My ${what} you asked:\n\n${lines.join("\n")}`
}
