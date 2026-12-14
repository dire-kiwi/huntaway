import Ionicons from "@expo/vector-icons/Ionicons"
import type { ComponentProps, ReactNode } from "react"
import {
  ActivityIndicator,
  KeyboardAvoidingView,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  type StyleProp,
  StyleSheet,
  Text,
  TextInput,
  type TextInputProps,
  type TextStyle,
  View,
  type ViewStyle,
} from "react-native"
import { useSafeAreaInsets } from "react-native-safe-area-context"
import type { Dictation } from "../state/dictation"
import { colors, radius, space, tint } from "../theme"

export type IconName = ComponentProps<typeof Ionicons>["name"]
type ButtonKind = "primary" | "secondary" | "danger" | "ghost"
type VStyle = StyleProp<ViewStyle>

export const Icon = (p: { name: IconName; size?: number; color?: string; style?: StyleProp<TextStyle> }) => (
  <Ionicons name={p.name} size={p.size ?? 18} color={p.color ?? colors.muted} style={p.style} />
)

export const Input = ({ style, ...props }: TextInputProps) => <TextInput placeholderTextColor={colors.faint} style={[s.box, s.input, style]} {...props} />

export const KeyboardView = (p: { offset?: number; style?: VStyle; children: ReactNode }) => (
  <KeyboardAvoidingView
    style={p.style ?? s.screen}
    behavior={Platform.OS === "ios" ? "padding" : undefined}
    keyboardVerticalOffset={Platform.OS === "ios" ? (p.offset ?? 0) : 0}
  >
    {p.children}
  </KeyboardAvoidingView>
)

export const Tap = (p: {
  label: string
  onPress?: (() => void) | undefined
  role?: "button" | "link"
  disabled?: boolean
  busy?: boolean
  selected?: boolean
  expanded?: boolean
  hitSlop?: number
  pressedStyle?: VStyle | null
  style?: VStyle
  children: ReactNode
}) => (
  <Pressable
    accessibilityRole={p.role ?? "button"}
    accessibilityLabel={p.label}
    accessibilityState={{
      ...(p.disabled !== undefined ? { disabled: p.disabled } : {}),
      ...(p.busy !== undefined ? { busy: p.busy } : {}),
      ...(p.selected !== undefined ? { selected: p.selected } : {}),
      ...(p.expanded !== undefined ? { expanded: p.expanded } : {}),
    }}
    disabled={p.disabled}
    hitSlop={p.hitSlop}
    onPress={p.onPress}
    style={({ pressed }) => [p.style, p.disabled && s.disabled, pressed && (p.pressedStyle === undefined ? s.pressed : p.pressedStyle)]}
  >
    {p.children}
  </Pressable>
)

export function Button(p: {
  title: string
  onPress: () => void
  kind?: ButtonKind
  icon?: IconName
  disabled?: boolean
  busy?: boolean
  small?: boolean
  style?: VStyle
}) {
  const kind = p.kind ?? "secondary"
  const off = Boolean(p.disabled || p.busy)
  const color = kind === "danger" ? colors.red : kind === "ghost" ? colors.muted : colors.fg
  return (
    <Tap
      label={p.title}
      disabled={off}
      busy={Boolean(p.busy)}
      onPress={p.onPress}
      style={[s.row, s.center, s.box, s.button, p.small && s.small, s[kind], p.style]}
    >
      {p.busy ? (
        <ActivityIndicator size="small" color={colors.fg} />
      ) : (
        <>
          {p.icon && <Icon name={p.icon} size={p.small ? 15 : 17} color={color} />}
          <Text style={[s.buttonText, p.small && { fontSize: 14 }, { color }]}>{p.title}</Text>
        </>
      )}
    </Tap>
  )
}

export const IconButton = (p: { icon: IconName; label: string; onPress: () => void; color?: string; size?: number; disabled?: boolean; style?: VStyle }) => (
  <Tap label={p.label} disabled={Boolean(p.disabled)} hitSlop={8} onPress={p.onPress} style={[s.center, s.iconButton, p.style]}>
    <Icon name={p.icon} size={p.size ?? 22} color={p.color ?? colors.fg} />
  </Tap>
)

export function MicButton(p: { dictation: Dictation; text: string; size?: number; style?: VStyle }) {
  if (!p.dictation.available) return null
  const size = p.size ?? 44
  const on = p.dictation.phase !== null
  const busy = p.dictation.phase === "starting" || p.dictation.phase === "stopping"
  const color = on ? colors.red : colors.muted
  return (
    <Tap
      label={on ? "Stop dictating" : "Dictate"}
      busy={busy}
      selected={on}
      hitSlop={4}
      onPress={() => p.dictation.toggle(p.text)}
      style={[
        s.center,
        s.circle,
        {
          width: size,
          height: size,
          backgroundColor: on ? tint(colors.red, 0.16) : colors.raised,
          borderColor: on ? tint(colors.red, 0.7) : colors.lineStrong,
        },
        p.style,
      ]}
    >
      {busy ? <ActivityIndicator size="small" color={color} /> : <Icon name={on ? "mic" : "mic-outline"} size={size >= 44 ? 20 : 18} color={color} />}
    </Tap>
  )
}

export const Chip = (p: { label: string; selected?: boolean; onPress?: () => void; color?: string; icon?: IconName }) => (
  <Tap label={p.label} selected={Boolean(p.selected)} onPress={p.onPress} pressedStyle={null} style={[s.row, s.box, s.chip, p.selected && s.chipSelected]}>
    {p.color && <View style={[s.dot, { backgroundColor: p.color }]} />}
    {p.icon && <Icon name={p.icon} size={14} color={p.selected ? colors.fg : colors.muted} />}
    <Text style={[s.chipText, p.selected && s.chipTextSelected]} numberOfLines={1}>
      {p.label}
    </Text>
  </Tap>
)

export function Pill(p: {
  label: string
  color: string
  icon?: IconName
  busy?: boolean
  onPress?: () => void
  accessibilityLabel?: string
  role?: "button" | "link"
}) {
  const inner = (
    <View style={[s.row, s.pill, { backgroundColor: tint(p.color, 0.14) }]}>
      {p.busy ? (
        <ActivityIndicator size={10} color={p.color} />
      ) : p.icon ? (
        <Icon name={p.icon} size={12} color={p.color} />
      ) : (
        <View style={[s.dot, { backgroundColor: p.color }]} />
      )}
      <Text style={[s.pillText, { color: p.color }]} numberOfLines={1}>
        {p.label}
      </Text>
    </View>
  )
  return p.onPress ? (
    <Tap role={p.role ?? "button"} label={p.accessibilityLabel ?? p.label} hitSlop={8} onPress={p.onPress}>
      {inner}
    </Tap>
  ) : (
    inner
  )
}

export const Empty = (p: { title: string; hint?: string; icon?: IconName; children?: ReactNode }) => (
  <View style={s.empty}>
    {p.icon && <Icon name={p.icon} size={36} color={colors.lineStrong} />}
    <Text style={s.emptyTitle}>{p.title}</Text>
    {p.hint && <Text style={s.emptyHint}>{p.hint}</Text>}
    {p.children}
  </View>
)

export const ErrorText = (p: { children: ReactNode }) => <Text style={s.error}>{p.children}</Text>

export function Section(p: { title: string; count?: number; color?: string; right?: ReactNode; open?: boolean; onPress?: () => void }) {
  const body = (
    <>
      <View style={s.row}>
        {p.color && <View style={[s.dot, { backgroundColor: p.color }]} />}
        <Text style={s.sectionText}>{p.title}</Text>
        {p.count !== undefined && <Text style={s.sectionCount}>{p.count}</Text>}
      </View>
      {p.right ?? (p.open !== undefined && <Icon name={p.open ? "chevron-down" : "chevron-forward"} size={14} color={colors.faint} />)}
    </>
  )
  return p.onPress ? (
    <Tap label={p.title} {...(p.open !== undefined ? { expanded: p.open } : {})} onPress={p.onPress} pressedStyle={null} style={[s.row, s.between, s.section]}>
      {body}
    </Tap>
  ) : (
    <View style={[s.row, s.between, s.section]}>{body}</View>
  )
}

export function Sheet(p: { title: string; onClose: () => void; children: ReactNode; footer?: ReactNode }) {
  const insets = useSafeAreaInsets()
  return (
    <Modal visible transparent animationType="slide" onRequestClose={p.onClose}>
      <KeyboardView style={s.sheetBack}>
        <Pressable style={StyleSheet.absoluteFill} accessibilityLabel="Close" onPress={p.onClose} />
        <View style={[s.sheet, { paddingBottom: Math.max(insets.bottom, space.lg) }]} accessibilityViewIsModal>
          <View style={s.grabber} />
          <View style={[s.row, s.between, { paddingHorizontal: space.lg, paddingBottom: space.sm }]}>
            <Text style={s.sheetTitle} accessibilityRole="header">
              {p.title}
            </Text>
            <IconButton icon="close" label="Close" color={colors.muted} onPress={p.onClose} />
          </View>
          <ScrollView keyboardShouldPersistTaps="handled" contentContainerStyle={{ paddingHorizontal: space.sm, gap: 2 }}>
            {p.children}
          </ScrollView>
          {p.footer !== undefined && <View style={{ paddingHorizontal: space.lg, paddingTop: space.md }}>{p.footer}</View>}
        </View>
      </KeyboardView>
    </Modal>
  )
}

export const ConfirmSheet = (p: {
  title: string
  confirm: string
  kind?: ButtonKind
  icon?: IconName
  onClose: () => void
  onConfirm: () => void
  children: ReactNode
}) => (
  <Sheet
    title={p.title}
    onClose={p.onClose}
    footer={
      <View style={[s.row, { justifyContent: "flex-end" }]}>
        <Button title="Cancel" kind="ghost" onPress={p.onClose} />
        <Button title={p.confirm} kind={p.kind ?? "primary"} {...(p.icon ? { icon: p.icon } : {})} onPress={p.onConfirm} />
      </View>
    }
  >
    {p.children}
  </Sheet>
)

export const SheetRow = (p: {
  label: string
  detail?: string
  icon?: IconName
  dot?: string
  selected?: boolean
  danger?: boolean
  disabled?: boolean
  onPress: () => void
}) => (
  <Tap
    label={p.label}
    selected={Boolean(p.selected)}
    disabled={Boolean(p.disabled)}
    onPress={p.onPress}
    pressedStyle={{ backgroundColor: colors.raised }}
    style={[s.row, s.sheetRow]}
  >
    {p.icon && <Icon name={p.icon} size={20} color={p.danger ? colors.red : colors.muted} />}
    {p.dot && <View style={[s.dot, { backgroundColor: p.dot, marginHorizontal: 6 }]} />}
    <View style={s.flex1}>
      <Text style={[s.body, { color: p.danger ? colors.red : colors.fg }]} numberOfLines={1}>
        {p.label}
      </Text>
      {p.detail !== undefined && (
        <Text style={s.faint} numberOfLines={1}>
          {p.detail}
        </Text>
      )}
    </View>
    {p.selected && <Icon name="checkmark" size={18} color={colors.accent} />}
  </Tap>
)

export const s = StyleSheet.create({
  screen: { flex: 1, backgroundColor: colors.bg },
  flex1: { flex: 1 },
  row: { flexDirection: "row", alignItems: "center", gap: space.sm },
  between: { justifyContent: "space-between" },
  center: { alignItems: "center", justifyContent: "center" },
  wrap: { flexDirection: "row", flexWrap: "wrap", gap: space.sm },
  box: { borderWidth: 1, borderColor: colors.line },
  circle: { width: 44, height: 44, borderRadius: radius.pill, borderWidth: 1, borderColor: colors.lineStrong, backgroundColor: colors.raised },
  button: { minHeight: 46, paddingHorizontal: space.lg, borderRadius: radius.md, gap: 6 },
  small: { minHeight: 36, paddingHorizontal: space.md, borderRadius: radius.sm },
  primary: { backgroundColor: colors.accentStrong, borderColor: colors.accentStrong },
  secondary: { backgroundColor: colors.raised },
  danger: { backgroundColor: tint(colors.red, 0.1), borderColor: tint(colors.red, 0.3) },
  ghost: { backgroundColor: "transparent", borderColor: "transparent" },
  disabled: { opacity: 0.45 },
  pressed: { opacity: 0.7 },
  buttonText: { color: colors.fg, fontSize: 15, fontWeight: "600" },
  iconButton: { minWidth: 36, minHeight: 36, borderRadius: radius.pill },
  chip: { gap: 6, paddingHorizontal: space.md, height: 34, borderRadius: radius.pill, backgroundColor: colors.panel },
  chipSelected: { borderColor: colors.accent, backgroundColor: tint(colors.accent, 0.16) },
  chipText: { color: colors.muted, fontSize: 14, maxWidth: 200 },
  chipTextSelected: { color: colors.fg },
  pill: { gap: 5, paddingHorizontal: 8, height: 22, borderRadius: radius.pill, flexShrink: 1 },
  pillText: { fontSize: 12, fontWeight: "600", flexShrink: 1 },
  dot: { width: 8, height: 8, borderRadius: 4 },
  empty: { padding: space.xl * 1.5, alignItems: "center", gap: space.md },
  emptyTitle: { color: colors.muted, fontSize: 16, fontWeight: "600", textAlign: "center" },
  emptyHint: { color: colors.faint, fontSize: 14, textAlign: "center", lineHeight: 20 },
  error: { color: colors.red, fontSize: 14 },
  section: { paddingHorizontal: space.lg, paddingTop: space.lg, paddingBottom: space.sm, minHeight: 44 },
  sectionText: { color: colors.muted, fontSize: 13, fontWeight: "700" },
  sectionCount: { color: colors.faint, fontSize: 13 },
  card: {
    marginHorizontal: space.md,
    marginVertical: 4,
    padding: space.md,
    borderRadius: radius.md,
    backgroundColor: colors.panel,
    borderWidth: 1,
    borderColor: colors.line,
    gap: 6,
  },
  title: { color: colors.fg, fontSize: 16, fontWeight: "600", lineHeight: 21 },
  body: { color: colors.fg, fontSize: 15, lineHeight: 21 },
  muted: { color: colors.muted, fontSize: 14, lineHeight: 19 },
  faint: { color: colors.faint, fontSize: 12 },
  label: { color: colors.muted, fontSize: 13, fontWeight: "600" },
  input: { minHeight: 46, borderRadius: radius.md, backgroundColor: colors.panel2, color: colors.fg, paddingHorizontal: space.md, fontSize: 16 },
  sheetBack: { flex: 1, justifyContent: "flex-end", backgroundColor: "rgba(0,0,0,0.55)" },
  sheet: {
    maxHeight: "88%",
    backgroundColor: colors.panel,
    borderTopLeftRadius: radius.lg,
    borderTopRightRadius: radius.lg,
    borderTopWidth: 1,
    borderColor: colors.line,
    paddingTop: space.sm,
  },
  grabber: { alignSelf: "center", width: 36, height: 4, borderRadius: 2, backgroundColor: colors.lineStrong, marginBottom: space.sm },
  sheetTitle: { color: colors.fg, fontSize: 17, fontWeight: "700" },
  sheetRow: { gap: space.md, minHeight: 48, paddingHorizontal: space.sm, paddingVertical: 6, borderRadius: radius.sm },
})
