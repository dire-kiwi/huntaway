import { mutate } from "@huntaway/client"
import { type PermissionAnswer, RequestId, TaskId, type ThreadRequest } from "@huntaway/contracts"
import { useState } from "react"
import { Text, View } from "react-native"
import { inputText, isBoardQuestion, isOpen, shortToolName } from "../logic/thread"
import { type Run, useAction } from "../state/core"
import { colors, space, tint } from "../theme"
import { Markdown } from "./markdown"
import { Button, Chip, ErrorText, Icon, Input, s } from "./ui"

const DISMISSED = "The user dismissed these questions without answering them."
const answer = (host: string, id: string, a: PermissionAnswer) => mutate("permissions.answer", host, { id: RequestId.make(id), answer: a })

const outcomeText = (r: ThreadRequest): string => {
  const o = r.resolution?.outcome
  return o === "allow"
    ? r.type === "plan"
      ? "Plan approved"
      : "Allowed"
    : o === "deny"
      ? r.type === "plan"
        ? "Sent back"
        : "Denied"
      : o === "answer"
        ? "Answered"
        : "Dismissed"
}

const requestTitle = (r: ThreadRequest): string =>
  r.type === "permission"
    ? `Allow ${shortToolName(r.name)}?`
    : r.type === "plan"
      ? "The agent has a plan"
      : r.questions.length === 1
        ? (r.questions[0]?.header ?? "A question")
        : `${r.questions.length} questions`

export function RequestCard(p: { host: string; taskId: string; request: ThreadRequest }) {
  const [{ busy, error }, run] = useAction()
  const { request: r } = p
  if (!isOpen(r))
    return (
      <View style={[s.row, { paddingHorizontal: space.lg, paddingVertical: 4 }]}>
        <Icon name={r.resolution?.outcome === "deny" ? "close-circle-outline" : "checkmark-circle-outline"} size={14} color={colors.faint} />
        <Text style={[s.faint, s.flex1, { fontSize: 13 }]} numberOfLines={1}>
          {requestTitle(r)} · {outcomeText(r)}
        </Text>
      </View>
    )
  const reply = (a: PermissionAnswer) => run(answer(p.host, r.id, a))
  return (
    <View style={[s.card, { borderColor: tint(colors.amber, 0.6), padding: space.lg, gap: space.sm }]}>
      <View style={s.row}>
        <Icon
          name={r.type === "permission" ? "shield-half-outline" : r.type === "plan" ? "map-outline" : "help-circle-outline"}
          size={18}
          color={colors.amber}
        />
        <Text style={[s.title, s.flex1]}>{requestTitle(r)}</Text>
      </View>
      {r.type === "permission" && <PermissionBody request={r} busy={busy} reply={reply} />}
      {r.type === "plan" && <PlanBody request={r} busy={busy} reply={reply} />}
      {r.type === "question" && <QuestionBody host={p.host} taskId={p.taskId} request={r} busy={busy} run={run} reply={reply} />}
      {error && <ErrorText>{error}</ErrorText>}
    </View>
  )
}

function PermissionBody(p: { request: Extract<ThreadRequest, { type: "permission" }>; busy: boolean; reply: (a: PermissionAnswer) => void }) {
  const said = inputText(p.request.input) || (p.request.title ?? "")
  return (
    <>
      {said !== "" && (
        <Text
          style={[s.muted, { fontFamily: "monospace", fontSize: 13, padding: space.sm, borderRadius: 8, backgroundColor: colors.raised }]}
          numberOfLines={8}
        >
          {said}
        </Text>
      )}
      <View style={s.row}>
        <Button title="Allow" kind="primary" icon="checkmark" busy={p.busy} style={s.flex1} onPress={() => p.reply({ decision: "allow" })} />
        <Button title="Deny" kind="danger" icon="close" disabled={p.busy} style={s.flex1} onPress={() => p.reply({ decision: "deny" })} />
      </View>
      <Button title="Always allow in this thread" kind="ghost" small disabled={p.busy} onPress={() => p.reply({ decision: "allow_always" })} />
    </>
  )
}

function PlanBody(p: { request: Extract<ThreadRequest, { type: "plan" }>; busy: boolean; reply: (a: PermissionAnswer) => void }) {
  const [feedback, setFeedback] = useState<string | null>(null)
  return (
    <>
      <Markdown text={p.request.plan} />
      {feedback === null ? (
        <View style={s.wrap}>
          <Button title="Approve" kind="primary" icon="checkmark" busy={p.busy} onPress={() => p.reply({ decision: "allow", mode: "default" })} />
          <Button title="Approve, accept edits" disabled={p.busy} onPress={() => p.reply({ decision: "allow", mode: "acceptEdits" })} />
          <Button title="Keep planning" kind="ghost" disabled={p.busy} onPress={() => setFeedback("")} />
        </View>
      ) : (
        <>
          <Input placeholder="What should change?" value={feedback} onChangeText={setFeedback} multiline />
          <View style={s.row}>
            <Button title="Send back" kind="primary" busy={p.busy} onPress={() => p.reply({ decision: "deny", feedback: feedback.trim() })} />
            <Button title="Cancel" kind="ghost" onPress={() => setFeedback(null)} />
          </View>
        </>
      )}
    </>
  )
}

function QuestionBody(p: {
  host: string
  taskId: string
  request: Extract<ThreadRequest, { type: "question" }>
  busy: boolean
  run: Run
  reply: (a: PermissionAnswer) => void
}) {
  const { questions } = p.request
  const [picked, setPicked] = useState<ReadonlyArray<ReadonlyArray<string>>>(() => questions.map(() => []))
  const [typed, setTyped] = useState<ReadonlyArray<string>>(() => questions.map(() => ""))
  const board = isBoardQuestion(p.request)
  const answers = questions.map((_, i) => {
    const text = typed[i]?.trim() ?? ""
    return [...(picked[i] ?? []), ...(text ? [text] : [])]
  })
  const send = (list: ReadonlyArray<ReadonlyArray<string>>): void => {
    if (board) {
      const text = typed[0]?.trim() ?? ""
      p.run(
        mutate("threads.answerQuestion", p.host, {
          task_id: TaskId.make(p.taskId),
          request_id: p.request.id,
          choices: (list[0] ?? []).filter((c) => c !== text),
          text: text || null,
        }),
      )
    } else p.reply({ decision: "allow", answers: list.map((a) => [...a]) })
  }
  const single = questions.length === 1 && questions[0]?.multi_select !== true && (questions[0]?.options?.length ?? 0) > 0
  const pick = (qi: number, label: string, multi: boolean): void => {
    if (single && !multi) send([[label]])
    else setPicked((was) => was.map((x, i) => (i !== qi ? x : multi ? (x.includes(label) ? x.filter((v) => v !== label) : [...x, label]) : [label])))
  }
  return (
    <>
      {questions.map((q, qi) => {
        const options = q.options ?? []
        return (
          <View key={q.id} style={{ gap: 6 }}>
            <Text style={s.body}>{q.question}</Text>
            {options.length > 0 && (
              <View style={s.wrap}>
                {options.map((o) => (
                  <Chip
                    key={o.label}
                    label={o.label}
                    selected={picked[qi]?.includes(o.label) ?? false}
                    onPress={() => pick(qi, o.label, q.multi_select === true)}
                  />
                ))}
              </View>
            )}
            {(options.length === 0 || q.allow_other === true) && (
              <Input
                placeholder={options.length === 0 ? "Your answer" : "Or type an answer"}
                secureTextEntry={q.secret === true}
                value={typed[qi] ?? ""}
                onChangeText={(t) => setTyped((was) => was.map((x, i) => (i === qi ? t : x)))}
              />
            )}
          </View>
        )
      })}
      <View style={s.row}>
        <Button title="Send" kind="primary" icon="arrow-up" busy={p.busy} disabled={answers.some((a) => a.length === 0)} onPress={() => send(answers)} />
        {!board && <Button title="Dismiss" kind="ghost" disabled={p.busy} onPress={() => p.reply({ decision: "deny", message: DISMISSED })} />}
      </View>
    </>
  )
}
