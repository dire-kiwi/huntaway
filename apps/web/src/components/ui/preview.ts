import { useAtomValue } from "@effect/atom-react"
import { AsyncResult, Atom } from "effect/reactivity"
import { query } from "@huntaway/client"
import { useVisible } from "../../state/visibility"

export type PreviewUp = boolean | null

const notPolled: Atom.Atom<AsyncResult.AsyncResult<{ readonly up: boolean }>> = Atom.make(AsyncResult.initial())
const upOf = (r: AsyncResult.AsyncResult<{ readonly up: boolean }, unknown>): PreviewUp =>
  AsyncResult.isFailure(r) ? false : AsyncResult.isSuccess(r) ? r.value.up : null

export function usePreviewUp(url: string | null | undefined, host: string): PreviewUp {
  const visible = useVisible()
  const checked = useAtomValue<AsyncResult.AsyncResult<{ readonly up: boolean }, unknown>>(
    url ? query("board.previewStatus", host, { url }, { refresh: visible ? "2 seconds" : undefined }) : notPolled,
  )
  return url ? upOf(checked) : null
}
