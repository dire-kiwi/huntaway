//! What an agent is told of interactive replies (packages/a2ui/src/rules.ts): the board's own rules (where a block
//! goes, how a click comes back, updating a surface), then the A2UI Express contract and the components, as
//! `@a2ui/agent`'s prompt generator writes them for the board's catalogs. The generated part is recorded by
//! `scripts/fixtures.mjs` into `src/fixtures/express_rules.md` (the board's catalogs are fixed), and a test checks it
//! against the TypeScript's `rules(boardCatalogs())`.

use serde_json::Value;

/// The surface a block that names none is drawn on: its own, so two such blocks never collide.
pub const FALLBACK_SURFACE: &str = "reply";

/// What the board adds before the Express contract.
pub const BOARD_RULES: &str = r#"# Interactive replies on the Huntaway board

The board draws an A2UI Express block in your reply as UI, right where the block is in your message, in the board's own look. Use one when the user has something to pick, fill in or confirm, or when a card shows it better than prose (a choice between approaches, a short form, a checklist, a summary card). Don't use one for an ordinary answer, and don't use one for a question that must stop your turn: request_user_input is for that.

- Write your reply as usual and put the block on lines of its own: a line `<a2ui>`, the Express, then a line `</a2ui>`. Never in a code fence (a block in a fence is shown as code).
- Name each surface with `surface("<id>")` as the block's first line: a short id, unique in this thread (`"approach"`, `"release-form"`).
- A button's action is `Event("<name>", {<key>: <value or $/path>})`. When the user clicks it, you get a message from them whose last part is the action as JSON in a ```a2ui-action fence: `{"surfaceId", "name", "sourceComponentId", "context"}`, where `context` holds what the Event named, resolved (bind fields to data paths, e.g. `TextField("Title", $/form/title)`, and pass them: `Event("save", {title: $/form/title})`). Act on it as on any message of theirs.
- The surface stays drawn, and the user's first click on it locks all of it until you draw it again: the board sends one click per surface. So give a surface one question or one submit button (a form's fields and its Save button are one), and give questions the user should answer separately a surface each. To change it, or to unlock it (say, to show what you did with the choice), reply with `surface("<id>", update=true)` and its new `root`: the board draws the new version where the old one was and greys out the earlier copy. `surface("<id>")` alone for an id already used fails.
- Data paths start at the surface's root (`$/form/title`); set starting values with `$/form/title = "…"`.
- If you aren't sure a block is right, check it with the a2ui_check board tool before you send it: it says what's wrong, as the board would.
"#;

/// The Express contract and components for the board's catalogs (`boardCatalogs()`), as `@a2ui/agent` 0.1's prompt
/// generator writes them.
pub const EXPRESS_RULES: &str = include_str!("fixtures/express_rules.md");

/// The rules for the board's catalogs, as `a2ui_rules` gives them (`rules(boardCatalogs())`).
pub fn board_rules() -> String {
    format!("{BOARD_RULES}\n{EXPRESS_RULES}")
}

/// The surfaces a block's messages create, change or delete.
pub fn surface_ids_of(messages: &[Value]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for m in messages {
        let Value::Object(m) = m else { continue };
        for (key, body) in m {
            if key == "version" {
                continue;
            }
            if let Some(Value::String(id)) = body.as_object().and_then(|b| b.get("surfaceId"))
                && !ids.contains(id)
            {
                ids.push(id.clone());
            }
        }
    }
    ids
}

/// An error's message without the generic help line the parser appends.
pub fn error_text(message: &str) -> &str {
    message.split(" - Help:").next().unwrap_or("")
}
