import { Cause, Option } from "effect"
import { AsyncResult } from "effect/reactivity"
import { Loader2 } from "lucide-react"
import type { ReactNode } from "react"
import { errorText } from "../../state/mutation"
import { ErrorBox } from "./Modal"

export const resultError = (result: AsyncResult.AsyncResult<unknown, unknown>): string | null =>
  !AsyncResult.isFailure(result) || Cause.hasInterruptsOnly(result.cause) ? null : errorText(Cause.squash(result.cause))

export const resultValue = <A,>(result: AsyncResult.AsyncResult<A, unknown>): A | undefined => Option.getOrUndefined(AsyncResult.value(result))

const SPINNER = <Loader2 size={13} className="animate-spin" />
const errorBox = (message: string): ReactNode => <ErrorBox>{message}</ErrorBox>

export function Loading<A, E>({
  result,
  children,
  waiting = SPINNER,
  failed = errorBox,
}: {
  readonly result: AsyncResult.AsyncResult<A, E>
  readonly children: (value: A, refreshing: boolean) => ReactNode
  readonly waiting?: ReactNode
  readonly failed?: (message: string) => ReactNode
}) {
  const error = resultError(result)
  if (error !== null) return <>{failed(error)}</>
  const value = resultValue(result)
  return <>{value === undefined ? waiting : children(value, result.waiting)}</>
}
