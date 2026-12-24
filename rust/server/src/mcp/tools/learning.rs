//! What a learning thread's agent does with its subject: the objectives, the quiz and the guide.

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::app::App;
use crate::error::Res;
use crate::learning::quiz::{self, Asked};
use crate::learning::{guide, on};
use crate::mcp::{Caller, Told, no};
use crate::platform::db::Tx;
use crate::platform::row::Cols;
use crate::runs::run;

pub const TOOLS: [&str; 9] =
    ["learning_get", "learning_set", "quiz_ask", "quiz_prepare", "quiz_hint", "quiz_mark", "learning_finish", "guide_publish", "guide_answer"];

const ASKED: &str = "The user is shown the question card. End your turn now, without the answer or a hint to it; their answer comes as their next message.";
const HINTED: &str =
    "The user is shown the question's card again, with your hint. End your turn now, without the answer; their answer comes as their next message.";
const PREPARED: &str = "The board has the question, with its answer. Return this id to the thread, which asks it with quiz_ask's prepared; don't return the \
                        answer or a hint to it.";

fn read<T: DeserializeOwned>(args: &Value) -> Told<T> {
    serde_json::from_value(args.clone()).map_err(|e| no(format!("the arguments don't read: {e}")))
}

pub fn run(app: &App, caller: &Caller, tool: &str, args: Value) -> Told<Value> {
    let (run, task) = caller.local(tool)?;
    let call = &caller.call;
    let word = |name: &str| args[name].as_str().unwrap_or_default();
    // The board says what the thread waits for once its turn ends.
    let waits = |t: &Tx<'_>, asked: &Asked| run::update(t, &run.id, &Cols::new().set("attention", &asked.attention));
    let shown = |t: &Tx<'_>, asked: Asked, note: &str| -> Res<Value> {
        waits(t, &asked)?;
        Ok(json!({"ok": true, "question": asked.id, "note": note}))
    };
    Ok(match tool {
        "learning_get" => app.read(|t| quiz::brief(t, task))?,
        "learning_set" => {
            let input = read(&args)?;
            app.tx(|t| quiz::set(t, task, &input))?
        }
        "quiz_ask" => {
            let input = read(&args)?;
            app.tx(|t| shown(t, quiz::ask(t, task, call, &input)?, ASKED))?
        }
        "quiz_prepare" => {
            let input = read(&args)?;
            json!({"ok": true, "prepared": app.tx(|t| quiz::prepare(t, task, &input))?, "note": PREPARED})
        }
        "quiz_hint" => app.tx(|t| shown(t, quiz::hint(t, task, call, word("hint"))?, HINTED))?,
        "quiz_mark" => {
            let input = read(&args)?;
            app.tx(|t| quiz::mark(t, task, &input))?
        }
        "learning_finish" => {
            let summary = args["summary"].as_str().map(str::to_owned);
            app.tx(|t| quiz::finish(t, task, summary.as_ref(), args["paused"] == true))?
        }
        "guide_publish" => {
            app.read(|t| on(t))?;
            let pages: Vec<String> = read(&args["pages"]).unwrap_or_default();
            guide::publish(app, task, &pages)?
        }
        _ => app.tx(|t| {
            let mut told = guide::answer(t, task, word("comment"), word("answer"))?;
            if let Some(again) = quiz::reopen(t, task, call)? {
                waits(t, &again)?;
                let what = "was waiting for the user's answer: its card is open again under this. End your turn now, without its answer or a hint to it.";
                told["quiz"] = format!("{} {what}", again.id).into();
            }
            Ok(told)
        })?,
    })
}
