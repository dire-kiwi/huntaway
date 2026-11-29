// HE-137: what a guide's page shares with its blocks (docs/plan/16-learning.md, "The guide on the web"): the subject it
// is of, the questions asked on it, the one being written, and the one pointed at.
import type { GuideComment, GuideFileRef, SubjectId } from "@huntaway/contracts"
import { createContext, useContext } from "react"

/** The subject whose guide is on screen, on its host: whose repository and folder its editors and language servers work in. */
export interface Workspace {
  readonly host: string
  readonly subject: SubjectId
}

/** A question being written: where it will be, and what it's about. */
export interface Draft {
  /** The block it's written under; null for one on the page as a whole. */
  readonly block: number | null
  /** The passage selected ("" for none). */
  readonly quote: string
  /** The words just before the passage, in its block. */
  readonly before?: string | undefined
  /** An editor's file, and the lines selected in it. */
  readonly file?: GuideFileRef | undefined
  readonly start?: number | undefined
  readonly end?: number | undefined
  /** What the question starts as ("Check my work on this file."). */
  readonly text?: string | undefined
}

export interface GuideContextValue {
  readonly at: Workspace
  /** The page's path. */
  readonly page: string
  /** The questions asked on this page. */
  readonly comments: ReadonlyArray<GuideComment>
  /** Whether a question can be asked: the subject's thread, whose agent answers, is still there. */
  readonly canAsk: boolean
  readonly draft: Draft | null
  readonly setDraft: (draft: Draft | null) => void
  /** The question pointed at (its passage is marked stronger), by id. */
  readonly active: string | null
  readonly setActive: (id: string | null) => void
}

export const GuideContext = createContext<GuideContextValue | null>(null)

/** The page a block is on. */
export function useGuide(): GuideContextValue {
  const value = useContext(GuideContext)
  if (value === null) throw new Error("a guide's block outside its page")
  return value
}
