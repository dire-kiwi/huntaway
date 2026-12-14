import { type HostTask, unreadInReview } from "@huntaway/client"
import { Text, View } from "react-native"
import { agentNote, ago } from "../logic/board"
import { openTask } from "../state/board"
import { AGENT_COLOR, colors, STATUS_COLOR } from "../theme"
import { Pill, s, Tap } from "./ui"

export function TaskCard({ task: t, project, now }: { task: HostTask; project?: string | undefined; now: number }) {
  const agent = agentNote(t)
  const fresh = unreadInReview(t)
  const checks = t.pr_checks?.outcome
  const reason = t.status === "needs_attention" ? t.attention_reason : null
  return (
    <Tap
      role="link"
      label={`${t.key} ${t.title}`}
      onPress={() => openTask(t.host_id, t.id)}
      pressedStyle={{ backgroundColor: colors.panel2 }}
      style={[s.card, fresh && { borderColor: STATUS_COLOR.in_review }]}
    >
      <View style={s.row}>
        <View style={[s.dot, { backgroundColor: STATUS_COLOR[t.status] }]} />
        <Text style={[s.faint, s.flex1]} numberOfLines={1}>
          {project === undefined ? t.key : `${t.key} · ${project}`}
        </Text>
        <Text style={s.faint}>{ago(t.last_activity_at, now)}</Text>
      </View>
      <Text style={s.title} numberOfLines={2}>
        {t.title}
      </Text>
      {reason !== null && (
        <Text style={[s.muted, { color: colors.amber }]} numberOfLines={2}>
          {reason}
        </Text>
      )}
      {(agent !== null || fresh || checks === "failed" || checks === "pending") && (
        <View style={[s.wrap, { gap: 6, paddingTop: 2 }]}>
          {agent && <Pill label={agent.label} color={AGENT_COLOR[agent.state]} busy={agent.state === "working"} icon="time-outline" />}
          {fresh && <Pill label="New in review" color={STATUS_COLOR.in_review} icon="eye-outline" />}
          {checks === "failed" && <Pill label="Checks failed" color={colors.red} icon="close-circle-outline" />}
          {checks === "pending" && <Pill label="Checks running" color={colors.muted} icon="ellipse-outline" />}
        </View>
      )}
    </Tap>
  )
}
