import type { QuestionRequest, RequestResolution } from "@huntaway/contracts"

export const CONNECTION_KINDS = ["google"] as const
export type ConnectionKind = (typeof CONNECTION_KINDS)[number]
export const LABELS: { readonly [K in ConnectionKind]: string } = { google: "Google" }

export interface ConnectionState {
  readonly connected: boolean
  readonly account: string | null
  readonly problem: string | null
}

export const SWEEP_EVERY = "30 seconds"
export const QUESTION_ID = "q"
export const SKIP = "Skip"
export const CONNECTED = "connected"
export const SKIPPED = "skipped"

export const connectedText = (kind: ConnectionKind, account: string | null): string =>
  `${LABELS[kind]} is connected now${account === null ? "" : ` (as ${account})`}. Carry on with what you were doing.`

export const skippedText = (kind: ConnectionKind): string => `The user skipped connecting ${LABELS[kind]}. Carry on without it.`
export const attentionOf = (kind: ConnectionKind): string => `Connect ${LABELS[kind]}`

export const ASKED =
  "The user is shown a card asking them to connect it, with your reason. End your turn now, saying briefly what you need it for; " +
  "you'll get a message when it's connected (carry on then) or when they skip it (carry on without it)."

export const alreadyConnected = (kind: ConnectionKind, account: string | null): string =>
  `${LABELS[kind]} is connected${account === null ? "" : ` as ${account}`}: no card was needed. If one of its tools failed, try it again; ` +
  "if it fails the same way, tell the user what it said."

export const unattended = (kind: ConnectionKind, problem: string | null): string =>
  `${LABELS[kind]} isn't connected${problem === null ? "" : ` (${problem})`}, and nobody is there to connect it during a routine's run, so no card ` +
  `was put up. Carry on without it, and say in your report that ${LABELS[kind]} isn't connected and that the user can set it up in ` +
  `Settings → Assistant → ${LABELS[kind]}.`

export const connectionRequest = (
  kind: ConnectionKind,
  reason: string,
  problem: string | null,
  callId: string,
): Omit<QuestionRequest, "id" | "resolution"> => ({
  type: "question",
  questions: [{ id: QUESTION_ID, question: attentionOf(kind), options: [{ label: SKIP }], multi_select: false, allow_other: false }],
  metadata: { connection: kind, reason, problem, call_id: callId },
})

export const connectionOf = (request: { readonly metadata?: Readonly<Record<string, unknown>> | undefined }): ConnectionKind | null =>
  CONNECTION_KINDS.find((k) => k === request.metadata?.["connection"]) ?? null

export const connectedResolution = (account: string | null): RequestResolution => ({
  outcome: "answer",
  answers: account === null ? { [QUESTION_ID]: [CONNECTED] } : { [QUESTION_ID]: [CONNECTED], account: [account] },
  message: account === null ? "Connected" : `Connected as ${account}`,
})
export const skippedResolution: RequestResolution = { outcome: "answer", answers: { [QUESTION_ID]: [SKIPPED] }, message: "Skipped" }
export const movedOnResolution: RequestResolution = { outcome: "cancel", message: "Expired: the conversation moved on before it was settled" }
