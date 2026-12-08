//! Settings → Experiments (packages/contracts/src/experiments.ts; docs/plan/09-frontend.md, Experiments): features still
//! being tried, each switched on or off for the whole board. The host keeps its switch as the `settings` row
//! `experiment_<id>` ("true" or none), which syncs like the other host-wide settings, and the clients and the server read
//! it from the host's settings (`HostSettings.experiments`, through [`known_experiments`]). The id type,
//! [`ExperimentId`], is generated.

pub use crate::contracts::ExperimentId;

/// An experiment as Settings → Experiments lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Experiment {
    pub id: ExperimentId,
    pub name: &'static str,
    pub description: &'static str,
}

/// Every experiment, in the order Settings → Experiments lists them. All are off until switched on.
pub const EXPERIMENTS: [Experiment; 7] = [
    Experiment {
        id: ExperimentId::FoldTurns,
        name: "Fold finished turns",
        description: "A finished turn's tool calls and its result line fold into one row, “Worked for 2m 10s · 7 steps”, with an amber dot if a step waited for approval and a red one if a step failed or was refused. Click it to see the steps.",
    },
    Experiment {
        id: ExperimentId::DraftCards,
        name: "Show outgoing mail and events as drafts",
        description: "When an agent asks to send a mail or to add or change a calendar event (the assistant's Google tools), its prompt shows the mail or the event as it will go out, rather than the tool's input: Send or Discard a mail, and edit its To, Subject and body before sending it (on Claude Code).",
    },
    Experiment {
        id: ExperimentId::CheckIns,
        name: "Assistant check-ins",
        description: "The assistant's Routines tab offers Add check-ins: at the times you pick (say 11:00 and 16:30 on weekdays) the assistant looks over your boards and messages you only if something needs you, and stays quiet otherwise. It leaves you be while you're talking to it.",
    },
    Experiment {
        id: ExperimentId::A2ui,
        name: "Interactive replies (A2UI)",
        description: "Agents are told they can put interactive UI in a reply: an A2UI block, drawn in the thread as cards, choices, forms and buttons in the board's look. What you pick or fill in goes back to the agent as your message. Blocks are drawn whether this is on or not; it decides whether new runs are told about them.",
    },
    Experiment {
        id: ExperimentId::CodeMode,
        name: "Claude Code's Code Mode",
        description: "New Claude Code conversations start in Code Mode (Claude Code's own experiment, CLAUDE_CODE_EXPERIMENTAL_CODE_MODE): the agent works by writing scripts that call its tools, rather than one tool call at a time. A conversation keeps the mode it started in, so switching this on or off applies to new conversations (a new task, or /new in a thread). Claude Code decides whether a conversation gets it (for now only on the Anthropic API, not through a gateway or cloud provider, and only for newer models); when it doesn't, the thread says why and the agent goes on with the ordinary tools.",
    },
    Experiment {
        id: ExperimentId::ClaudeChrome,
        name: "Claude in Chrome",
        description: "Claude Code runs start with Claude in Chrome on (its --chrome): the agent gets Claude Code's own tools for your real Chrome, with your tabs and sign-ins, beside the task's own browser. It needs the Claude extension installed in Chrome on the host the task runs on, signed in to the same Claude account; without it the tools are there but find no browser. Claude Code decides what asks: opening a site and acting on it ask first, but some tab and window tools (listing your tabs, closing one, resizing the window) don't. In Bypass nothing asks, and the extension is told to skip its own checks for sites too, so a Bypass task can go anywhere your Chrome is signed in. Reviews don't get the tools, and a project is kept out by turning off the server claude-in-chrome, by that name, under MCP servers in its settings. Applies from a thread's next run.",
    },
    Experiment {
        id: ExperimentId::Learning,
        name: "Learning",
        description: "Learn a subject from an agent, a part of a project or anything else: it writes a guide you read on the board, with the real code in editors you can explore and change and your questions about it answered in place, then quizzes you one question at a time, checking each answer against the code or its sources, until you know the subject. Each subject has its own thread and record of what you were asked and how well you know each objective, so you can stop and carry on later.",
    },
];

/// The experiments a host says are on (`HostSettings.experiments`) that this build has: none for a host too old to
/// say (`None`), and without those a newer host has that this build doesn't. In the host's order.
pub fn known_experiments(ids: Option<&[String]>) -> Vec<ExperimentId> {
    ids.unwrap_or_default()
        .iter()
        .filter_map(|id| ExperimentId::parse(id))
        .collect()
}

/// The `settings` key an experiment's switch is kept under: `experiment_<id>`.
pub fn experiment_key(id: ExperimentId) -> String {
    format!("experiment_{id}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{BoardEvent, BoardMessage, HostSettings, HostSettingsPatch};
    use serde_json::{Value, json};

    // HE-22: a host's settings say which experiments are on. A host one version behind doesn't say, and one ahead may
    // name an experiment this build doesn't have: its board must load all the same (docs/plan/05-protocol.md,
    // Versions).

    fn settings(extra: Value) -> Value {
        let mut s = json!({
            "default_model": null,
            "default_effort": null,
            "default_permission_mode": null,
            "scratch_host": null,
            "terminal_tools": [],
            "public_url": null,
            "release_prereleases": false,
            "settings_sync": false,
        });
        if let (Value::Object(s), Value::Object(extra)) = (&mut s, extra) {
            s.extend(extra);
        }
        s
    }

    fn snapshot(extra: Value) -> Value {
        json!({
            "type": "snapshot",
            "seq": 1,
            "profiles": [],
            "configs": [],
            "projects": [],
            "archived_projects": [],
            "tasks": [],
            "pens": [],
            "settings": settings(extra),
            "usage": [],
            "approvals": [],
        })
    }

    /// A board message's settings, or `None` when it doesn't decode (or has none).
    fn settings_of(input: Value) -> Option<HostSettings> {
        match serde_json::from_value::<BoardMessage>(input).ok()? {
            BoardMessage::Snapshot(s) => Some(s.settings),
            BoardMessage::BoardEvent(BoardEvent::SettingsChanged(e)) => Some(e.settings),
            BoardMessage::BoardEvent(_) => None,
        }
    }

    fn strings(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn decodes_settings_from_a_host_without_the_field_or_with_an_experiment_this_build_lacks() {
        let older = settings_of(snapshot(json!({}))).expect("an older host's snapshot decodes");
        assert_eq!(older.experiments, None);
        assert_eq!(known_experiments(older.experiments.as_deref()), vec![]);
        let newer = settings_of(snapshot(
            json!({ "experiments": ["fold_turns", "from_the_future"] }),
        ))
        .expect("a newer host's snapshot decodes");
        assert_eq!(
            newer.experiments,
            Some(strings(&["fold_turns", "from_the_future"]))
        );
        assert_eq!(
            known_experiments(newer.experiments.as_deref()),
            vec![ExperimentId::FoldTurns]
        );
        let changed = settings_of(json!({
            "type": "settings_changed",
            "seq": 2,
            "settings": settings(json!({ "experiments": ["from_the_future"] })),
        }))
        .expect("a newer host's settings_changed decodes");
        assert_eq!(changed.experiments, Some(strings(&["from_the_future"])));
        assert_eq!(known_experiments(changed.experiments.as_deref()), vec![]);
    }

    #[test]
    fn keeps_the_same_list_when_every_id_is_known() {
        let ids = strings(&["fold_turns", "learning", "a2ui"]);
        assert_eq!(
            known_experiments(Some(&ids)),
            vec![
                ExperimentId::FoldTurns,
                ExperimentId::Learning,
                ExperimentId::A2ui
            ]
        );
    }

    #[test]
    fn takes_only_known_ids_in_a_patch() {
        let patch: HostSettingsPatch =
            serde_json::from_value(json!({ "experiments": ["fold_turns"] })).unwrap();
        assert_eq!(patch.experiments, Some(vec![ExperimentId::FoldTurns]));
        assert_eq!(
            serde_json::to_value(&patch).unwrap(),
            json!({ "experiments": ["fold_turns"] })
        );
        assert!(
            serde_json::from_value::<HostSettingsPatch>(
                json!({ "experiments": ["from_the_future"] })
            )
            .is_err()
        );
    }

    #[test]
    fn the_list_is_the_id_types_and_the_servers() {
        let ids: Vec<ExperimentId> = EXPERIMENTS.iter().map(|e| e.id).collect();
        assert_eq!(ids, ExperimentId::ALL);
        let names: Vec<&str> = EXPERIMENTS.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(names, crate::domain::host_settings::EXPERIMENTS);
    }

    #[test]
    fn keys() {
        assert_eq!(
            experiment_key(ExperimentId::FoldTurns),
            "experiment_fold_turns"
        );
        assert_eq!(experiment_key(ExperimentId::A2ui), "experiment_a2ui");
    }
}
