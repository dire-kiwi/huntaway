import { useAtom, useAtomValue } from "@effect/atom-react"
import { type ComposerDraft, mutate, sendingAtom, sendMessage } from "@huntaway/client"
import { TaskId } from "@huntaway/contracts"
import { Cause, Effect } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { useEffect, useState } from "react"
import { ActivityIndicator, StyleSheet, Text, View } from "react-native"
import { useSafeAreaInsets } from "react-native-safe-area-context"
import { errorText, runExit, useAction } from "../state/core"
import { useDictation } from "../state/dictation"
import { colors, space } from "../theme"
import { ErrorText, Icon, Input, MicButton, s, Tap } from "./ui"

const draftByKey = Atom.family((_key: string) => Atom.make<ComposerDraft | null>(null).pipe(Atom.keepAlive))

export function Composer(p: {
  readonly host: string
  readonly taskId: string
  readonly running: boolean
  readonly queued?: string | null
  readonly queueable?: boolean
  readonly placeholder?: string
  readonly inset?: boolean
}) {
  const insets = useSafeAreaInsets()
  const ref = { host_id: p.host, task_id: p.taskId }
  const draftAtom = draftByKey(`${p.host}\u0000${p.taskId}`)
  const [draft, setDraft] = useAtom(draftAtom)
  const [result, send] = useAtom(sendMessage(ref))
  const sending = useAtomValue(sendingAtom(ref)) > 0
  const [stopping, stop] = useAction()
  const text = draft?.text ?? ""
  const write = (t: string) => setDraft((was) => (t === "" ? null : { text: t, files: was?.files ?? [] }))
  const dictation = useDictation(write)
  const typed = text.trim() !== ""
  const failed = AsyncResult.isFailure(result) && !Cause.hasInterruptsOnly(result.cause) ? errorText(Cause.squash(result.cause)) : null
  const [sent, setSent] = useState(false)
  useEffect(() => {
    if (!sent || sending) return undefined
    let shown = true
    runExit(Effect.sleep("1 second"), () => {
      if (shown) setSent(false)
    })
    return () => {
      shown = false
    }
  }, [sent, sending])
  const stops = p.running && !typed && !sending && !sent
  const sends = typed && !sending
  const go = (queue = false) => {
    if (stops) return stop(mutate("tasks.stop", p.host, { id: TaskId.make(p.taskId) }))
    dictation.drop()
    if (!sends) return
    setSent(true)
    send({ body: text.trim(), sent: text, files: [], draft: draftAtom, queue })
  }
  const busy = sending || stopping.busy
  const placeholder = p.placeholder ?? "Message the agent"
  return (
    <View style={[st.bar, { paddingBottom: space.sm + (p.inset ? insets.bottom : 0) }]}>
      {p.queued && (
        <View style={s.row}>
          <Icon name="time-outline" size={14} color={colors.faint} />
          <Text style={[s.faint, s.flex1]} numberOfLines={1}>
            Queued: {p.queued}
          </Text>
        </View>
      )}
      {failed && <ErrorText>{failed}</ErrorText>}
      {stopping.error && <ErrorText>{stopping.error}</ErrorText>}
      {dictation.error && <ErrorText>{dictation.error}</ErrorText>}
      <View style={[s.row, { alignItems: "flex-end" }]}>
        <Input
          style={st.field}
          multiline
          placeholder={dictation.phase === "listening" ? "Listening…" : p.running ? "Steer the agent" : placeholder}
          accessibilityLabel={placeholder}
          value={text}
          onChangeText={(t) => {
            dictation.edited(t)
            write(t)
          }}
        />
        <MicButton dictation={dictation} text={text} />
        {p.queueable && typed && (
          <Tap label="Queue for when the agent finishes its turn" disabled={!sends} onPress={() => go(true)} style={[s.center, s.circle]}>
            <Icon name="time-outline" size={20} color={colors.fg} />
          </Tap>
        )}
        <Tap
          label={stops ? "Stop the agent" : "Send"}
          disabled={(!stops && !sends) || stopping.busy}
          busy={busy}
          onPress={() => go()}
          style={[s.center, s.circle, !stops && { backgroundColor: colors.accentStrong, borderWidth: 0 }]}
        >
          {busy ? (
            <ActivityIndicator size="small" color={colors.fg} />
          ) : (
            <Icon name={stops ? "stop" : "arrow-up"} size={stops ? 18 : 22} color={stops ? colors.red : colors.fg} />
          )}
        </Tap>
      </View>
    </View>
  )
}

const st = StyleSheet.create({
  bar: { borderTopWidth: 1, borderTopColor: colors.line, backgroundColor: colors.panel, paddingHorizontal: space.md, paddingTop: space.sm, gap: 6 },
  field: { flex: 1, minHeight: 44, maxHeight: 140, paddingTop: 11, paddingBottom: 11, borderRadius: 22, paddingHorizontal: space.lg },
})
