import type { Project, Reviewer } from "@huntaway/contracts"
import { DEFAULT_MERGE, DEFAULT_REVIEW, DEFAULT_START } from "../../prompts/projectDefaults.ts"

const ownOr = (own: string | null | undefined, fallback: string): string => {
  const s = own?.trim()
  return s === undefined || s === "" ? fallback : s
}

export const projectStart = (project: Pick<Project, "start_prompt"> | null): string => ownOr(project?.start_prompt, DEFAULT_START)
export const projectReview = (project: Pick<Project, "review_prompt"> | null): string => ownOr(project?.review_prompt, DEFAULT_REVIEW)
export const reviewerInstructions = (project: Pick<Project, "review_prompt"> | null, own: Pick<Reviewer, "prompt">): string =>
  ownOr(own.prompt, projectReview(project))
export const projectMerge = (project: Pick<Project, "merge_prompt"> | null): string => ownOr(project?.merge_prompt, DEFAULT_MERGE)
