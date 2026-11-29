//! The board's A2UI catalogs and macros (packages/a2ui/src/board.ts and boardMacros.ts): what agents are taught and
//! checked against, and what the UI draws. A2UI's basic catalog, and the board's macros as a sidecar catalog: the
//! model calls a macro by name (`root = Choice("Which approach?", [{label: "A", value: "a"}, …])`), and
//! `MacroExpander::transform_to_transport` lowers it to basic components before it's drawn, so the renderer only knows
//! the basic catalog. Each macro sends the agent one event with what the user picked.

use std::sync::LazyLock;

use serde_json::{Value as Json, json};

use crate::builder::basic::{button, card, choice_picker, column, required, row, text};
use crate::builder::models::{Action, CheckRule, DataBinding, Record, Value, record};
use crate::catalog::{BASIC_CATALOG_ID, Catalog, PROTOCOL_VERSION, basic_catalog};
use crate::error::A2uiError;
use crate::macros::definition::{Macro, MacroInstance, RenderArgs, arg_str, define_macro};
use crate::macros::envelope::EnvelopeKeys;
use crate::macros::expander::{MacroExpander, MacroExpanderOptions, OnError};
use crate::macros::params::param;

/// `s.replace(/[^A-Za-z0-9_]/g, "_")`, by UTF-16 code unit as JavaScript does.
fn path_safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_string()
            } else {
                "_".repeat(c.len_utf16())
            }
        })
        .collect()
}

fn render_choice(args: &RenderArgs, instance: &MacroInstance) -> Result<Value, A2uiError> {
    let event = arg_str(args, "event")?;
    let button_label = arg_str(args, "button")?;
    let multiple = args
        .get("multiple")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let options = args
        .get("options")
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    let question = args.get("question").cloned().unwrap_or(Value::Null);
    // A data path of the instance's own (its component id), so two Choices on a surface (which agents are told not to
    // draw: a click locks the surface) still keep their picks apart.
    let picked = DataBinding::new(format!(
        "/choice/{}",
        path_safe(instance.id.as_deref().unwrap_or(event))
    ));
    let items = options.as_array().unwrap_or(&[]);
    let short = items.len() <= 4
        && items
            .iter()
            .all(|o| match o.as_object().and_then(|o| o.get("label")) {
                Some(Value::String(l)) => l.encode_utf16().count() <= 24,
                _ => true,
            });
    Ok(card(record([(
        "child",
        Value::from(column(record([(
            "children",
            Value::Array(vec![
                text(record([("text", question)])).into(),
                choice_picker(record([
                    ("options", options),
                    ("value", picked.clone().into()),
                    (
                        "variant",
                        if multiple {
                            "multipleSelection"
                        } else {
                            "mutuallyExclusive"
                        }
                        .into(),
                    ),
                    (
                        "displayStyle",
                        if short { "chips" } else { "checkbox" }.into(),
                    ),
                ]))
                .into(),
                row(record([
                    ("justify", Value::from("end")),
                    (
                        "children",
                        Value::Array(vec![
                            button(record([
                                ("child", text(record([("text", button_label)])).into()),
                                ("variant", "primary".into()),
                                (
                                    "action",
                                    Action::event_with(event, record([("choice", picked.clone())]))
                                        .into(),
                                ),
                                // Nothing picked, nothing to send: the button is disabled until there's a pick.
                                (
                                    "checks",
                                    Value::Array(vec![
                                        CheckRule::new(
                                            required(picked, Some(BASIC_CATALOG_ID)),
                                            Some("Pick an option first."),
                                        )
                                        .into(),
                                    ]),
                                ),
                            ]))
                            .into(),
                        ]),
                    ),
                ]))
                .into(),
            ]),
        )]))),
    )]))
    .into())
}

fn render_confirm(args: &RenderArgs, _: &MacroInstance) -> Result<Value, A2uiError> {
    let title = args.get("title").cloned().unwrap_or(Value::Null);
    let event = arg_str(args, "event")?;
    let mut children: Vec<Value> = vec![text(record([("text", title)])).into()];
    if let Some(detail) = args.get("detail") {
        children.push(
            text(record([
                ("text", detail.clone()),
                ("variant", "caption".into()),
            ]))
            .into(),
        );
    }
    let choice = |label: &str, confirmed: bool, primary: bool| -> Value {
        let mut props: Record = record([("child", Value::from(text(record([("text", label)]))))]);
        if primary {
            props.insert("variant".into(), "primary".into());
        }
        props.insert(
            "action".into(),
            Action::event_with(event, record([("confirmed", confirmed)])).into(),
        );
        button(props).into()
    };
    children.push(
        row(record([
            ("justify", Value::from("end")),
            (
                "children",
                Value::Array(vec![
                    choice(arg_str(args, "cancel")?, false, false),
                    choice(arg_str(args, "confirm")?, true, true),
                ]),
            ),
        ]))
        .into(),
    );
    Ok(card(record([(
        "child",
        Value::from(column(record([("children", Value::Array(children))]))),
    )]))
    .into())
}

static BOARD_MACROS: LazyLock<Vec<Macro>> = LazyLock::new(|| {
    let choice = define_macro(
        "Choice",
        Some(concat!(
            "A question with options to pick from and a button that sends the pick: you get the event `event` with context {choice: [the values picked]}. ",
            "The button stays disabled until something is picked. Four or fewer short options show as chips, more as a list. ",
            "A click locks its whole surface, so put one Choice on a surface: for several questions, give each a surface of its own.",
        )),
        vec![
            (
                "question",
                param::dynamic_string()
                    .describe("The question, as a line of text (simple Markdown)."),
            ),
            (
                "options",
                param::array(param::choice_picker_option())
                    .describe("The options, each {label, value}."),
            ),
            (
                "event",
                param::string()
                    .describe("The event the button sends.")
                    .with_default("choose"),
            ),
            (
                "button",
                param::string()
                    .describe("The button's label.")
                    .with_default("Choose"),
            ),
            (
                "multiple",
                param::boolean()
                    .describe("Whether the user may pick more than one.")
                    .with_default(false),
            ),
        ],
        render_choice,
    );
    let confirm = define_macro(
        "Confirm",
        Some(concat!(
            "Asks the user to confirm something: a title, an optional detail, and two buttons. Either sends the event `event`, ",
            "with context {confirmed: true} for the first and {confirmed: false} for the second.",
        )),
        vec![
            (
                "title",
                param::dynamic_string().describe("What to confirm, in a line (simple Markdown)."),
            ),
            (
                "detail",
                param::dynamic_string()
                    .describe("More about it, under the title.")
                    .optional(),
            ),
            (
                "confirm",
                param::string()
                    .describe("The confirming button's label.")
                    .with_default("Go ahead"),
            ),
            (
                "cancel",
                param::string()
                    .describe("The other button's label.")
                    .with_default("Cancel"),
            ),
            (
                "event",
                param::string()
                    .describe("The event either button sends.")
                    .with_default("confirm"),
            ),
        ],
        render_confirm,
    );
    [choice, confirm].into_iter().flatten().collect()
});

/// Every macro the board offers: `Choice` and `Confirm`.
pub fn board_macros() -> Vec<Macro> {
    BOARD_MACROS.clone()
}

/// An expander for the board's macros. The envelope keys are written bare (`catalogId`), as the published
/// `@a2ui/web_core` 0.15 reads them; a macro call that doesn't lower is an error, shown on its block, rather than a
/// component the renderer doesn't know.
pub fn board_expander() -> MacroExpander {
    MacroExpander::new(
        board_macros(),
        MacroExpanderOptions {
            envelope_keys: EnvelopeKeys::Bare,
            on_error: OnError::Raise,
            ..Default::default()
        },
    )
    .expect("the board's macros are valid")
}

/// The catalogs an agent writes against (the inference catalogs): the basic one and the macros'.
pub fn board_catalogs() -> Vec<Catalog> {
    board_expander()
        .transform_catalogs(&[basic_catalog()])
        .unwrap_or_default()
}

/// Where the board's `Choice` keeps its picks.
const CHOICE_PATH: &str = "/choice";

/// How a block's messages are lowered for the renderer: the macros expanded. One per thread (it tracks the surfaces).
///
/// A block that draws a `Choice` on a surface already there (`update=true`) first clears the surface's picks
/// (`/choice`): the update replaces the components and keeps the data, and the new `Choice` usually has the old one's
/// id (`root`), so it would start with the answer to the earlier question. Cleared before the block's own messages, so
/// a value it sets itself still holds.
#[derive(Debug, Clone)]
pub struct BoardTransform {
    expander: MacroExpander,
}

/// A new [`BoardTransform`], for one thread.
pub fn board_transform() -> BoardTransform {
    let mut expander = board_expander();
    let _ = expander.transform_catalogs(&[basic_catalog()]);
    BoardTransform { expander }
}

impl BoardTransform {
    /// Lowers one block's messages.
    pub fn apply(&mut self, messages: &[Json]) -> Result<Vec<Json>, A2uiError> {
        let mut out: Vec<Json> = choices_redrawn(messages).into_iter().map(|surface_id| json!({ "version": PROTOCOL_VERSION, "updateDataModel": { "surfaceId": surface_id, "path": CHOICE_PATH } })).collect();
        let messages: Vec<Json> = messages.iter().filter(|m| m.is_object()).cloned().collect();
        out.extend(self.expander.transform_to_transport(&messages, None)?);
        Ok(out)
    }
}

/// The surfaces a block's `updateComponents` draws a `Choice` on (an update: a new surface has no picks yet).
fn choices_redrawn(messages: &[Json]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for m in messages {
        let Some(body) = m.get("updateComponents").and_then(Json::as_object) else {
            continue;
        };
        let (Some(Json::String(sid)), Some(Json::Array(components))) =
            (body.get("surfaceId"), body.get("components"))
        else {
            continue;
        };
        if components
            .iter()
            .any(|c| c.get("component").and_then(Json::as_str) == Some("Choice"))
            && !ids.contains(sid)
        {
            ids.push(sid.clone());
        }
    }
    ids
}
