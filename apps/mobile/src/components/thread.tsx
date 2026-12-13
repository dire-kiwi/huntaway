import { useAtomSet, useAtomValue } from "@effect/atom-react"
import { clicksOf, segments } from "@huntaway/a2ui"
import { olderPage, threadAtom, threadPreviewAtom } from "@huntaway/client"
import type { Task } from "@huntaway/contracts"
import { useMemo, useRef, useState } from "react"
import { ActivityIndicator, FlatList, StyleSheet, Text, View } from "react-native"
import { foldTools, type Shown, shortToolName, threadRows, type ToolRow, toolsSummary } from "../logic/thread"
import { openPage } from "../state/board"
import { colors, radius, space, tint } from "../theme"
import { Markdown } from "./markdown"
import { RequestCard } from "./requests"
import { Button, Empty, ErrorText, Icon, IconButton, s, Tap } from "./ui"

const TOOL_COLOR: Readonly<Record<string, string>> = {
  pending: colors.faint,
  running: colors.blue,
  completed: colors.muted,
  failed: colors.red,
  denied: colors.red,
  cancelled: colors.faint,
}

const ToolLine = ({ call }: { readonly call: ToolRow }) => (
  <View style={[s.row, { paddingVertical: 3 }]}>
    <Text style={{ color: TOOL_COLOR[call.status] ?? colors.faint, fontSize: 13, fontWeight: "600" }}>{shortToolName(call.name)}</Text>
    <Text style={[s.faint, s.flex1, { fontSize: 13 }]} numberOfLines={1}>
      {call.summary}
    </Text>
  </View>
)

function Tools(p: { readonly calls: ReadonlyArray<ToolRow>; readonly open: boolean; readonly onToggle: () => void }) {
  const { label, running, failed } = toolsSummary(p.calls)
  const last = p.calls[p.calls.length - 1]
  const mark = running ? (
    <ActivityIndicator size="small" color={colors.blue} />
  ) : (
    <Icon name="construct-outline" size={15} color={failed > 0 ? colors.red : colors.faint} />
  )
  if (p.calls.length === 1 && last)
    return (
      <View style={[s.row, s.box, st.toolsBox, st.toolsHead]}>
        {mark}
        <View style={s.flex1}>
          <ToolLine call={last} />
        </View>
      </View>
    )
  return (
    <View style={[s.box, st.toolsBox]}>
      <Tap label={label} expanded={p.open} onPress={p.onToggle} style={[s.row, st.toolsHead]}>
        {mark}
        <Text style={{ color: failed > 0 ? colors.red : colors.muted, fontSize: 13, fontWeight: "600" }}>{label}</Text>
        <Text style={[s.faint, s.flex1, { fontSize: 13 }]} numberOfLines={1}>
          {p.open || !last ? "" : `${shortToolName(last.name)} ${last.summary}`}
        </Text>
        <Icon name={p.open ? "chevron-up" : "chevron-down"} size={14} color={colors.faint} />
      </Tap>
      {p.open && (
        <View style={st.toolsList}>
          {p.calls.map((call) => (
            <ToolLine key={call.key} call={call} />
          ))}
        </View>
      )}
    </View>
  )
}

const userText = (text: string): string => {
  const found = clicksOf(text)
  return found === null ? text : [...found.clicks.map((c) => c.label || c.action.name), found.rest].filter(Boolean).join("\n\n")
}

function RowView(p: { readonly row: Shown; readonly host: string; readonly taskId: string; readonly open: boolean; readonly onToggle: (k: string) => void }) {
  const { row } = p
  switch (row.type) {
    case "user":
      return (
        <View style={st.bubble}>
          <Text style={[s.body, { fontSize: 16, lineHeight: 22 }]} selectable>
            {userText(row.text)}
          </Text>
        </View>
      )
    case "text":
      return (
        <View style={st.textRow}>
          {segments(row.text).map((part) =>
            part.kind === "markdown" ? (
              <Markdown key={`md@${part.offset}`} text={part.text} />
            ) : (
              <Text key={`a2ui@${part.offset}`} style={[s.faint, { fontStyle: "italic", paddingVertical: 4 }]}>
                An interactive reply: open the task on the board in a browser to use it.
              </Text>
            ),
          )}
        </View>
      )
    case "tools":
      return <Tools calls={row.calls} open={p.open} onToggle={() => p.onToggle(row.key)} />
    case "doc":
      return (
        <Tap
          role="link"
          label={`Document ${row.doc.slug}`}
          onPress={() => openPage(row.doc.page)}
          pressedStyle={{ backgroundColor: colors.panel2 }}
          style={[s.card, s.row, { borderColor: tint(colors.accent, 0.5) }]}
        >
          <Icon name="document-text" size={22} color={colors.accent} />
          <View style={s.flex1}>
            <Text style={s.title} numberOfLines={1}>
              {row.doc.slug}
            </Text>
            <Text style={s.faint}>{row.doc.version === null ? "Document" : `Document · version ${row.doc.version}`}</Text>
          </View>
          <Icon name="chevron-forward" size={16} color={colors.faint} />
        </Tap>
      )
    case "notice":
      return (
        <Text
          numberOfLines={4}
          style={[s.faint, st.notice, { color: row.level === "error" ? colors.red : row.level === "warning" ? colors.amber : colors.faint }]}
        >
          {row.text}
        </Text>
      )
    case "report":
      return (
        <View style={s.card}>
          <Text style={s.label}>
            {row.automation} · {row.outcome}
          </Text>
          <Markdown text={row.text} />
        </View>
      )
    case "failed":
      return (
        <View style={[s.card, s.row, { borderColor: tint(colors.red, 0.5), alignItems: "flex-start" }]}>
          <Icon name="alert-circle" size={18} color={colors.red} />
          <View style={s.flex1}>
            <ErrorText>{row.text}</ErrorText>
          </View>
        </View>
      )
    case "request":
      return <RequestCard host={p.host} taskId={p.taskId} request={row.request} />
  }
  return null
}

export function ThreadView(p: { readonly host: string; readonly task: Task; readonly emptyTitle?: string }) {
  const ref = { host_id: p.host, task_id: p.task.id }
  const view = useAtomValue(threadAtom(ref))
  const preview = useAtomValue(threadPreviewAtom(ref))
  const older = useAtomSet(olderPage(ref))
  const list = useRef<FlatList<Shown>>(null)
  const [opened, setOpened] = useState<ReadonlyArray<string>>([])
  const [away, setAway] = useState(false)
  const rows = useMemo(() => (view.snap === null ? [] : foldTools(threadRows(view.snap)).toReversed()), [view.snap])
  if (view.failed !== null) return <Empty icon="alert-circle-outline" title={view.failed} />
  if (view.snap === null) return <ActivityIndicator style={{ marginTop: 32 }} color={colors.accent} />
  const toggle = (key: string) => setOpened((was) => (was.includes(key) ? was.filter((k) => k !== key) : [...was, key]))
  return (
    <View style={s.flex1}>
      <FlatList
        ref={list}
        inverted
        data={rows}
        extraData={opened}
        keyExtractor={(row) => row.key}
        renderItem={({ item }) => <RowView row={item} host={p.host} taskId={p.task.id} open={opened.includes(item.key)} onToggle={toggle} />}
        contentContainerStyle={[{ paddingVertical: space.sm, flexGrow: 1 }, rows.length === 0 && { justifyContent: "center" }]}
        keyboardShouldPersistTaps="handled"
        scrollEventThrottle={100}
        onScroll={(e) => {
          const far = e.nativeEvent.contentOffset.y > 500
          if (far !== away) setAway(far)
        }}
        ListEmptyComponent={
          <View style={{ transform: [{ scaleY: -1 }] }}>
            <Empty icon="chatbubbles-outline" title={p.task.running ? "The agent is starting…" : (p.emptyTitle ?? "No messages yet.")} />
          </View>
        }
        ListHeaderComponent={
          preview && preview.text !== "" ? (
            <View style={[st.textRow, { gap: 4 }]}>
              <Text style={[s.body, { fontSize: 16, lineHeight: 23 }]}>{preview.text}</Text>
              <ActivityIndicator size="small" color={colors.accent} style={{ alignSelf: "flex-start" }} />
            </View>
          ) : p.task.running && p.task.background_work?.idle !== true && p.task.status !== "needs_attention" ? (
            <View style={[s.row, { paddingHorizontal: space.lg, paddingVertical: space.sm }]}>
              <ActivityIndicator size="small" color={colors.blue} />
              <Text style={s.faint}>The agent is working…</Text>
            </View>
          ) : undefined
        }
        ListFooterComponent={
          (view.snap.start ?? 0) > 0 ? (
            <Button title="Earlier messages" small kind="ghost" icon="arrow-up" busy={view.loading} onPress={() => older()} style={{ margin: space.md }} />
          ) : undefined
        }
      />
      {away && (
        <IconButton
          icon="arrow-down"
          label="Jump to the latest"
          size={20}
          onPress={() => list.current?.scrollToOffset({ offset: 0, animated: true })}
          style={[s.circle, st.jump]}
        />
      )}
    </View>
  )
}

const st = StyleSheet.create({
  toolsBox: { marginHorizontal: space.md, marginVertical: 3, borderRadius: radius.sm, backgroundColor: colors.panel },
  toolsHead: { minHeight: 40, paddingHorizontal: space.md },
  toolsList: { paddingHorizontal: space.md, paddingBottom: space.sm, borderTopWidth: 1, borderTopColor: colors.line, paddingTop: 6 },
  bubble: {
    alignSelf: "flex-end",
    maxWidth: "86%",
    marginHorizontal: space.md,
    marginVertical: 6,
    paddingHorizontal: 14,
    paddingVertical: 10,
    borderRadius: 18,
    borderBottomRightRadius: 6,
    backgroundColor: tint(colors.accent, 0.22),
  },
  textRow: { paddingHorizontal: space.lg, paddingVertical: 6 },
  notice: { paddingHorizontal: space.lg, paddingVertical: 4 },
  jump: { position: "absolute", right: space.md, bottom: space.md, width: 40, height: 40 },
})
