import { useAtomValue } from "@effect/atom-react"
import { agentWorking, mutate, QUESTION_TOOLS } from "@huntaway/client"
import { RequestId } from "@huntaway/contracts"
import { router } from "expo-router"
import { useMemo } from "react"
import { SectionList, Text, View } from "react-native"
import { TaskCard } from "../../components/taskCard"
import { Button, Empty, ErrorText, Icon, s, Section, Tap } from "../../components/ui"
import { type InboxItem, needsAnswer } from "../../logic/board"
import { inputText, shortToolName } from "../../logic/thread"
import { inboxAtom, openTask, useBoard } from "../../state/board"
import { useAction, useNow } from "../../state/core"
import { colors, space, tint } from "../../theme"

function PromptCard({ item }: { item: Extract<InboxItem, { type: "prompt" }> }) {
  const [{ busy, error }, run] = useAction()
  const { prompt, task, host_id } = item
  const answersHere = !QUESTION_TOOLS.includes(prompt.tool_name) && prompt.tool_name !== "ExitPlanMode"
  const decide = (decision: "allow" | "deny") => run(mutate("permissions.answer", host_id, { id: RequestId.make(prompt.id), answer: { decision } }))
  const said = answersHere ? inputText(prompt.input) : ""
  return (
    <Tap
      role="link"
      label={task ? `${task.key} ${task.title}` : "A prompt"}
      onPress={() => openTask(host_id, prompt.task_id)}
      pressedStyle={null}
      style={[s.card, { borderColor: tint(colors.amber, 0.6) }]}
    >
      <Text style={s.faint} numberOfLines={1}>
        {task ? `${task.key} · ${task.title}` : prompt.task_id}
      </Text>
      <View style={s.row}>
        <Icon name={answersHere ? "shield-half-outline" : "help-circle-outline"} size={18} color={colors.amber} />
        <Text style={[s.title, s.flex1]}>
          {answersHere ? `Allow ${shortToolName(prompt.tool_name)}?` : prompt.tool_name === "ExitPlanMode" ? "A plan to approve" : "A question for you"}
        </Text>
      </View>
      {said !== "" && (
        <Text style={[s.muted, { fontFamily: "monospace", fontSize: 13 }]} numberOfLines={3}>
          {said}
        </Text>
      )}
      {answersHere ? (
        <View style={[s.row, { paddingTop: 2 }]}>
          <Button title="Allow" kind="primary" icon="checkmark" busy={busy} style={s.flex1} onPress={() => decide("allow")} />
          <Button title="Deny" kind="danger" icon="close" disabled={busy} style={s.flex1} onPress={() => decide("deny")} />
        </View>
      ) : (
        <Button title="Open to answer" icon="chatbubble-ellipses-outline" onPress={() => openTask(host_id, prompt.task_id)} />
      )}
      {error && <ErrorText>{error}</ErrorText>}
    </Tap>
  )
}

function Working() {
  const working = useBoard((b) => Object.values(b.tasks).filter((t) => t.kind === "task" && agentWorking(t)).length)
  if (working === 0) return null
  const label = `${working} ${working === 1 ? "agent" : "agents"} working`
  return (
    <Tap
      role="link"
      label={label}
      onPress={() => router.navigate("/tasks")}
      style={[s.row, { marginHorizontal: space.md, marginBottom: space.xs, paddingHorizontal: space.md, height: 44 }]}
    >
      <Icon name="pulse" size={18} color={colors.blue} />
      <Text style={[s.muted, s.flex1]}>{label}</Text>
      <Icon name="chevron-forward" size={15} color={colors.faint} />
    </Tap>
  )
}

export default function InboxScreen() {
  const loaded = useBoard((b) => b.loaded)
  const projects = useBoard((b) => b.projects)
  const items = useAtomValue(inboxAtom)
  const now = useNow(60_000)
  const names = useMemo(() => new Map(projects.map((p) => [`${p.host_id}/${p.id}`, p.name])), [projects])
  const sections = useMemo(
    () =>
      [
        { title: "Waiting on you", data: items.filter(needsAnswer) },
        { title: "New in review", data: items.filter((it) => !needsAnswer(it)) },
      ].filter((sec) => sec.data.length > 0),
    [items],
  )
  return (
    <SectionList
      style={s.screen}
      sections={sections}
      keyExtractor={(it) => it.key}
      stickySectionHeadersEnabled={false}
      contentContainerStyle={{ paddingBottom: space.xl, flexGrow: 1 }}
      ListHeaderComponent={<Working />}
      ListEmptyComponent={
        loaded ? (
          <Empty icon="checkmark-circle-outline" title="Nothing waits on you." hint="Prompts, questions and finished work show here." />
        ) : (
          <Empty title="Loading the board…" />
        )
      }
      renderSectionHeader={({ section }) => <Section title={section.title} count={section.data.length} />}
      renderItem={({ item }) =>
        item.type === "prompt" ? (
          <PromptCard item={item} />
        ) : (
          <TaskCard task={item.task} project={names.get(`${item.task.host_id}/${item.task.project_id}`)} now={now} />
        )
      }
    />
  )
}
