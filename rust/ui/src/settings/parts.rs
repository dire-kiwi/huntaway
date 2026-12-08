//! What the settings pages share (settings/parts.tsx and the bits of ui/ they use): a section's heading, a group of
//! settings, a card, text with runs of code in it, and the facts about hosts and profiles several panels ask.

use gpui::{
    AnyElement, Div, Hsla, IntoElement, ParentElement, SharedString, Styled, StyledText, TextRun,
    div, font, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::Board;
use huntaway_protocol::host::Host;
use huntaway_widgets::help::Help;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};

/// Each panel's own state while the page is open.
#[derive(Default)]
pub struct Local {
    /// Keyboard shortcuts: the one a key is being picked for, and why the last key wasn't taken.
    pub picking: Option<&'static str>,
    pub problem: Option<(&'static str, String)>,
    /// Network access: the token shown in the board's URL.
    pub reveal: bool,
    /// Network access: the paired phones' list shows a PIN, so it's read every 2 seconds.
    pub pairing_shown: bool,
    /// Experiments: the list being saved, shown until the host's settings have it.
    pub experiments_saving: Option<Vec<String>>,
    /// Archived projects: the project last unarchived (host, id, name).
    pub unarchived: Option<(String, String, String)>,
    /// Hosts: the host being renamed.
    pub renaming: Option<String>,
    /// Voice input: what the last action was for.
    pub voice_doing: Option<String>,
    /// Voice input: a model downloads, so the status is read every second.
    pub voice_fast: bool,
    /// Assistant: what a Google check or set-up gave, by profile.
    pub google: std::collections::HashMap<String, serde_json::Value>,
    /// Assistant: the cards whose "How to connect" was opened or closed by hand.
    pub google_how: std::collections::HashSet<String>,
    /// A host's telemetry form as typed, and what its last Test gave.
    pub telemetry: Option<super::telemetry::TelemetryForm>,
    pub telemetry_tested: Option<serde_json::Value>,
    /// A host's agent defaults: a specific model is being typed.
    pub typing_model: bool,
    /// A host's terminal tools as edited, before they're saved: (id, name, command).
    pub terminal_draft: Option<Vec<(String, String, String)>>,
    /// A linked host's server (RemoteServer): the boot a restart started from, by host; the hosts downloading a
    /// release; the last status read of each.
    pub remote_watching: std::collections::HashMap<String, String>,
    pub remote_downloading: std::collections::HashSet<String>,
    pub remote_last: std::collections::HashMap<String, serde_json::Value>,
    /// A host's service (HostService): the boot a switch to it started from, by host.
    pub service_watching: std::collections::HashMap<String, String>,
    /// Computer use (HostDesktop): each host's last status and what its last Check said, the hosts installing Cua
    /// Driver, and which change runs.
    pub desktop_last: std::collections::HashMap<String, serde_json::Value>,
    pub desktop_check: std::collections::HashMap<String, String>,
    pub desktop_installing: std::collections::HashSet<String>,
    pub desktop_doing: Option<&'static str>,
    /// Releases: which of Check now and the prereleases switch ran last (its failure shows), by host; the switch's
    /// value until the host's status has it.
    pub release_last: std::collections::HashMap<String, &'static str>,
    pub prereleases: std::collections::HashMap<String, bool>,
    /// The desktop app's own update: its progress and failure, and the command just copied.
    pub shell_progress: std::collections::HashMap<String, serde_json::Value>,
    pub shell_error: std::collections::HashMap<String, String>,
    pub copied: Option<String>,
    /// Each host's Update (hosts/hostUpdate.ts), by host id, for as long as the page is open.
    pub host_updates: std::collections::HashMap<String, super::host_update::UpdateState>,
    /// Skills and MCP: the host whose tools are shown, once settled.
    pub tools_host: Option<String>,
    /// A project's Skills and MCP tab.
    pub tools_tab: super::project_tools::ToolsTab,
    /// Skills and MCP: which section is open.
    pub tools_open: Option<String>,
    /// A project's Remove merged worktrees: what it did with each done task's worktree.
    pub merged_results: Option<Vec<serde_json::Value>>,
    /// A project's Prompts: the system prompt's options, and the last preview read.
    pub system_prompt: SystemPromptOptions,
    pub system_prompt_shown: Option<serde_json::Value>,
    /// A project's settings: what its forms hold before they're saved.
    pub project: super::project::Draft,
    /// Notifications: this browser's permission and push subscription as last read, and the push panel's state.
    pub push: super::notifications::PushState,
}

/// The options a project's system prompt is shown for (`SystemPromptOptions`): its type, labels, and the worktree,
/// agent and plan mode picked (None: the project's).
#[derive(Clone, Debug)]
pub struct SystemPromptOptions {
    pub kind: String,
    pub labels: Vec<String>,
    pub worktree: Option<bool>,
    pub runtime: Option<String>,
    pub plan: Option<bool>,
}

impl Default for SystemPromptOptions {
    fn default() -> Self {
        Self {
            kind: "task".into(),
            labels: vec![],
            worktree: None,
            runtime: None,
            plan: None,
        }
    }
}

/// Whether a host can run agents (`canRunAgents`).
pub fn can_run_agents(h: &Host) -> bool {
    h.connected && h.agents != Some(false)
}

/// The host new profiles go on (`defaultAgentHost`): this one if it holds projects, else the first usable one that
/// does, else this one if it can run agents, else the first that can.
pub fn default_agent_host(board: &Board) -> Option<String> {
    let projects = |h: &Host| can_run_agents(h) && super::hosts::role_of(board, h) != "access";
    let usable = |h: &Host| can_run_agents(h);
    let hosts = &board.hosts;
    hosts
        .iter()
        .find(|h| h.local && projects(h))
        .or_else(|| hosts.iter().find(|h| usable(h) && projects(h)))
        .or_else(|| hosts.iter().find(|h| h.local && can_run_agents(h)))
        .or_else(|| hosts.iter().find(|h| usable(h)))
        .map(|h| h.id.clone())
}

/// A host's name, or the start of its id when the board doesn't have it.
pub fn host_name(board: &Board, id: &str) -> String {
    board
        .hosts
        .iter()
        .find(|h| h.id == id)
        .map(|h| h.name.clone())
        .unwrap_or_else(|| id.chars().take(8).collect())
}

/// A profile's configs by name (`profileConfigLabel`).
pub fn profile_config_label(board: &Board, host_id: &str, config_ids: &[String]) -> String {
    let names: Vec<String> = config_ids
        .iter()
        .filter_map(|id| {
            board
                .claude_configs
                .iter()
                .find(|c| &*c.host_id == host_id && &c.id == id)
                .map(|c| c.name.clone())
        })
        .collect();
    if names.is_empty() {
        "Claude's default config".into()
    } else {
        names.join(", ")
    }
}

/// How long ago an ISO time was, as `timeAgo` says it.
pub fn time_ago(iso: &str) -> String {
    let then = crate::data::parse_time(iso).unwrap_or(0);
    huntaway_widgets::time::time_ago(then, huntaway_widgets::time::now_ms())
}

/// A section's heading (`PanelHeading`): its name with the help behind a ? beside it, its buttons at the right, and
/// what it's for in a line under it. `small` is for a section among others on a longer page.
pub fn panel_heading(
    title: &str,
    description: Option<SharedString>,
    help: Option<Vec<AnyElement>>,
    small: bool,
    buttons: Vec<AnyElement>,
) -> Div {
    let size = if small { 13. } else { 15. };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .min_h(px(28.))
                .gap_x(px(12.))
                .gap_y(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_px(size)
                                .line_height(px(size * 1.5))
                                .semibold()
                                .child(SharedString::from(title.to_string()))
                                .a11y(Node::new(Role::Heading(2)).text(title.to_string())),
                        )
                        .children(help.map(|h| {
                            Help::new(
                                SharedString::from(format!("help-{title}")),
                                title.to_string(),
                            )
                            .children(h)
                        })),
                )
                .when(!buttons.is_empty(), |d| {
                    d.child(
                        div()
                            .ml_auto()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(px(8.))
                            .children(buttons),
                    )
                }),
        )
        .children(description.map(|d| Para::new(d, theme::faint(), 12.5, 18.75)))
}

/// Help's paragraphs from plain strings.
pub fn help_text(paragraphs: &[&str]) -> Vec<AnyElement> {
    paragraphs
        .iter()
        .map(|p| {
            div()
                .child(huntaway_a11y::text(SharedString::from(p.to_string())))
                .into_any_element()
        })
        .collect()
}

/// A help paragraph with `<code>` in it: `(is_code, text)` parts.
pub fn help_code(parts: &[(bool, &str)]) -> AnyElement {
    div()
        .child(huntaway_a11y::styled(huntaway_widgets::text::with_code(
            parts,
            theme::muted(),
            theme::fg(),
        )))
        .into_any_element()
}

/// Settings of a tab that belong together (`Group`): a heading with its help, a line above it.
pub fn group(title: &str, help: Option<Vec<AnyElement>>, children: Vec<AnyElement>) -> Div {
    div()
        .relative()
        .child(huntaway_a11y::open(Node::new(Role::Region)))
        .flex()
        .flex_col()
        .gap(px(20.))
        .border_t_1()
        .border_color(theme::line())
        .pt(px(20.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_px(13.)
                        .semibold()
                        .text_color(theme::fg())
                        .child(SharedString::from(title.to_string()))
                        .a11y(Node::new(Role::Heading(3)).text(title.to_string())),
                )
                .children(help.map(|h| {
                    Help::new(
                        SharedString::from(format!("help-{title}")),
                        title.to_string(),
                    )
                    .children(h)
                })),
        )
        .children(children)
}

/// A bordered box with round corners (`rounded-xl border border-line`).
pub fn card() -> Div {
    div()
        .relative()
        .child(huntaway_a11y::open(
            Node::new(Role::Generic).attr("class", "rounded-xl border border-line"),
        ))
        .rounded(px(12.))
        .border_1()
        .border_color(theme::line())
}

/// A line of red text for an error (`text-xs text-red-400`).
pub fn error_line(text: impl Into<SharedString>) -> Div {
    div()
        .relative()
        .child(huntaway_a11y::open(
            Node::new(Role::Generic).attr("class", "text-xs text-red-400"),
        ))
        .text_tw_xs()
        .text_color(tw::red_400())
        .child(huntaway_a11y::text(text.into()))
}

/// Text in runs of its own font and colour, wrapping as one paragraph: "Running ", `v0.1.0` in the mono…
#[derive(Default)]
pub struct Rich {
    text: String,
    runs: Vec<TextRun>,
    links: Vec<(std::ops::Range<usize>, SharedString)>,
}

impl Rich {
    pub fn new() -> Self {
        Self::default()
    }

    fn push(mut self, text: &str, family: &'static str, color: Hsla) -> Self {
        if text.is_empty() {
            return self;
        }
        self.text.push_str(text);
        self.runs.push(TextRun {
            len: text.len(),
            font: font(family),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        self
    }

    pub fn sans(self, text: &str, color: impl Into<Hsla>) -> Self {
        self.push(text, theme::SANS, color.into())
    }

    pub fn mono(self, text: &str, color: impl Into<Hsla>) -> Self {
        self.push(text, theme::MONO, color.into())
    }

    /// Words that open `url` in a new tab (`<a className="text-accent">`), where the text is a [`Para`].
    pub fn link(mut self, text: &str, url: &str) -> Self {
        let at = self.text.len();
        self.links
            .push((at..at + text.len(), url.to_string().into()));
        self.sans(text, theme::accent())
    }

    pub fn build(self) -> huntaway_a11y::Semantic {
        huntaway_a11y::styled(StyledText::new(self.text).with_runs(self.runs))
    }
}

/// The round dot of a status (`h-1.5 w-1.5 rounded-full`).
pub fn dot(size: f32, color: impl Into<Hsla>) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(color.into())
}

/// A row's label in the settings' small type: `text-[12.5px] text-muted`.
pub fn small_muted() -> Div {
    div().text_px(12.5).text_color(theme::muted())
}

/// `text-[11.5px] text-faint`, truncated: the line of facts under a row's name.
pub fn facts(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_px(11.5)
        .text_color(theme::faint())
        .child(huntaway_a11y::text(text.into()))
}

/// A select as the settings' forms have them (`selectClass`): `h-8 w-full rounded-md border border-line bg-panel px-2
/// text-[13px]`.
pub fn select_style<S: Styled>(s: S) -> S {
    s.h(px(32.))
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .px(px(8.))
        .text_size(px(13.))
        .text_color(theme::fg())
}

/// A small select in a row (`h-7 rounded-md border border-line bg-panel px-1.5 text-[12.5px]`).
pub fn small_select_style<S: Styled>(s: S) -> S {
    s.h(px(28.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .px(px(6.))
        .text_size(px(12.5))
        .text_color(theme::fg())
}

/// Snaps a length as Chromium snaps a box's edge: to the nearest pixel, a half up.
pub fn snap(y: f32) -> f32 {
    (y + 0.001).round()
}

/// A column of `items` (each with its height as Chromium lays it out, fractional: 31.5 for a `py-1.5` row of 13px
/// text) `gap` apart, starting `offset` below a whole pixel. GPUI lays out whole pixels, so a column of 31.5px rows
/// drifts half a pixel a row; this places each where Chromium snaps it, in a box of the height between its snapped
/// edges.
pub fn stack(offset: f32, gap: f32, items: Vec<(f32, AnyElement)>) -> Div {
    stack_gaps(
        offset,
        items
            .into_iter()
            .enumerate()
            .map(|(i, (h, el))| (if i == 0 { 0. } else { gap }, h, el))
            .collect(),
    )
}

/// [`stack`] with a gap of its own before each item: `(gap, height, item)`.
pub fn stack_gaps(offset: f32, items: Vec<(f32, f32, AnyElement)>) -> Div {
    let base = snap(offset);
    let mut y = offset;
    let mut out = div().relative().flex_none().w_full();
    for (gap, h, el) in items {
        y += gap;
        let (t, b) = (snap(y), snap(y + h));
        out = out.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(t - base))
                .h(px(b - t))
                .child(el),
        );
        y += h;
    }
    out.h(px(snap(y) - base))
}

/// A paragraph laid out as Chromium lays it out: its lines `line` px apart, fractional (18.75 for 12.5px text on 1.5),
/// where GPUI's own text rounds the line height to a whole pixel and a five-line paragraph ends a pixel and more from
/// where Chromium's does, with everything under it. It wraps at its width, and is as tall as its lines.
pub struct Para {
    text: SharedString,
    runs: Vec<TextRun>,
    links: Vec<(std::ops::Range<usize>, SharedString)>,
    size: gpui::Pixels,
    line: gpui::Pixels,
}

impl Para {
    pub fn new(
        text: impl Into<SharedString>,
        color: impl Into<Hsla>,
        size: f32,
        line: f32,
    ) -> Self {
        Rich::new().sans(&text.into(), color).para(size, line)
    }
}

impl Rich {
    /// The text as a [`Para`] of `size` px on lines `line` px apart.
    pub fn para(self, size: f32, line: f32) -> Para {
        Para {
            text: self.text.into(),
            runs: self.runs,
            links: self.links,
            size: px(size),
            line: px(line),
        }
    }
}

fn wrap(
    window: &mut gpui::Window,
    para: (&SharedString, &[TextRun], gpui::Pixels),
    width: Option<gpui::Pixels>,
) -> Vec<gpui::WrappedLine> {
    let (text, runs, size) = para;
    window
        .text_system()
        .shape_text(text.clone(), size, runs, width, None)
        .map(|l| l.into_vec())
        .unwrap_or_default()
}

impl Para {
    /// Where the text at `range` is drawn, a box for each line it's on.
    fn boxes(
        &self,
        lines: &[gpui::WrappedLine],
        range: &std::ops::Range<usize>,
        bounds: gpui::Bounds<gpui::Pixels>,
    ) -> Vec<gpui::Bounds<gpui::Pixels>> {
        let (Some(l), true) = (lines.first(), lines.len() == 1) else {
            return vec![];
        };
        let at = |i| l.position_for_index(i, self.line).unwrap_or_default();
        let mut out: Vec<gpui::Bounds<gpui::Pixels>> = vec![];
        // Word by word, so that a link broken over two lines has both.
        let text = &self.text[range.clone()];
        let mut from = range.start;
        for word in text.split_inclusive(' ') {
            let end = from + word.trim_end().len();
            let (a, b) = (at(from), at(end));
            let top = if a.y == b.y {
                a
            } else {
                gpui::point(px(0.), b.y)
            };
            let word_box = gpui::Bounds::from_corners(
                bounds.origin + top,
                bounds.origin + gpui::point(b.x, b.y + self.line),
            );
            match out.last_mut().filter(|o| o.top() == word_box.top()) {
                Some(o) => *o = o.union(&word_box),
                None => out.push(word_box),
            }
            from += word.len();
        }
        out
    }
}

impl gpui::Element for Para {
    type RequestLayoutState = ();
    type PrepaintState = (Vec<gpui::WrappedLine>, Vec<(gpui::Hitbox, SharedString)>);

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut gpui::Window,
        _: &mut gpui::App,
    ) -> (gpui::LayoutId, ()) {
        let (text, runs, size, line) = (self.text.clone(), self.runs.clone(), self.size, self.line);
        let id = window.request_measured_layout(
            gpui::Style::default(),
            move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    gpui::AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let lines = wrap(window, (&text, &runs, size), width);
                let rows: usize = lines.iter().map(|l| l.wrap_boundaries.len() + 1).sum();
                let widest = lines
                    .iter()
                    .map(|l| l.unwrapped_layout.width)
                    .fold(px(0.), |a, b| if b > a { b } else { a });
                gpui::Size {
                    width: width.unwrap_or(widest),
                    height: line * rows.max(1) as f32,
                }
            },
        );
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut gpui::Window,
        _: &mut gpui::App,
    ) -> Self::PrepaintState {
        let lines = wrap(
            window,
            (&self.text, &self.runs, self.size),
            Some(bounds.size.width),
        );
        if self.links.is_empty() {
            huntaway_a11y::leaf(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Paragraph).text(self.text.clone()),
                bounds,
                window,
            );
            return (lines, vec![]);
        }
        // A paragraph with links is its runs of text and its links, as the page's `<p>` is.
        let node = |role, text: &str| huntaway_a11y::Node::new(role).text(text.to_string());
        let open = huntaway_a11y::begin(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Paragraph),
            bounds,
            window,
        );
        let mut boxes = vec![];
        let mut at = 0;
        for (range, url) in &self.links {
            let before = node(huntaway_a11y::Role::Text, &self.text[at..range.start]);
            huntaway_a11y::leaf(before, bounds, window);
            let parts = self.boxes(&lines, range, bounds);
            if let Some(first) = parts.first() {
                let link = node(huntaway_a11y::Role::Link, &self.text[range.clone()])
                    .attr("href", url.clone())
                    .attr("target", "_blank");
                huntaway_a11y::leaf(link, *first, window);
            }
            boxes.extend(parts.into_iter().map(|b| {
                (
                    window.insert_hitbox(b, gpui::HitboxBehavior::Normal),
                    url.clone(),
                )
            }));
            at = range.end;
        }
        let rest = node(huntaway_a11y::Role::Text, &self.text[at..]);
        huntaway_a11y::leaf(rest, bounds, window);
        huntaway_a11y::end(open);
        (lines, boxes)
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        (lines, links): &mut Self::PrepaintState,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) {
        for (hitbox, url) in links.drain(..) {
            window.set_cursor_style(gpui::CursorStyle::PointingHand, &hitbox);
            window.on_mouse_event(move |e: &gpui::MouseUpEvent, phase, window, cx| {
                if phase.bubble()
                    && e.button == gpui::MouseButton::Left
                    && hitbox.is_hovered(window)
                {
                    cx.stop_propagation();
                    huntaway_widgets::links::open_url(cx, &url);
                }
            });
        }
        let mut origin = bounds.origin;
        for l in lines.iter() {
            let _ = l.paint(origin, self.line, gpui::TextAlign::Left, None, window, cx);
            origin.y += self.line * (l.wrap_boundaries.len() + 1) as f32;
        }
    }
}
