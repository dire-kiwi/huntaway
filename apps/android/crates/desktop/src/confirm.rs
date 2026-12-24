//! Whether to do what can't be undone, asked over what it is done from (`useConfirm` in apps/web/src/components/ui).

use std::rc::Rc;

use rune::{El, Tx, row, spacer};
use serde_json::Value;

use crate::action::Action;
use crate::state::{State, Top};
use crate::ui::{self, Kind, Look};

type Then = Box<dyn Fn(&mut State, Value)>;

/// What is asked, and the call that does it.
pub struct Confirm {
    pub title: String,
    pub body: String,
    /// What the button says.
    pub does: &'static str,
    pub host: String,
    /// Nothing when all there is to do is `then`.
    pub method: &'static str,
    pub payload: Value,
    /// Runs with what the host answered.
    pub then: Then,
}

pub fn ask(s: &mut State, asked: Confirm) {
    s.confirming = Action::default();
    s.top.push(Top::Confirm(Rc::new(asked)));
}

fn is_open(s: &State, asked: &Rc<Confirm>) -> bool {
    s.top.iter().any(|top| matches!(top, Top::Confirm(open) if Rc::ptr_eq(open, asked)))
}

fn go(s: &mut State, asked: &Rc<Confirm>) {
    if asked.method.is_empty() {
        s.top.retain(|top| !matches!(top, Top::Confirm(open) if Rc::ptr_eq(open, asked)));
        return (asked.then)(s, Value::Null);
    }
    let Some(client) = s.client.clone().filter(|_| !s.confirming.busy()) else { return };
    s.confirming.begin();
    let asked = asked.clone();
    s.when(client.call(&asked.host, asked.method, asked.payload.clone()), move |s, answer, _| {
        let open = is_open(s, &asked);
        match answer {
            Ok(answer) => {
                (asked.then)(s, answer);
                s.top.retain(|top| !matches!(top, Top::Confirm(open) if Rc::ptr_eq(open, &asked)));
            }
            Err(why) if open => s.confirming.end(Some(why.text)),
            // It was closed before its answer came.
            Err(why) => s.say(format!("{}: {}", asked.title, why.text)),
        }
    });
}

pub fn view(s: &State, asked: &Rc<Confirm>) -> El {
    let go_on = asked.clone();
    let look = Look { busy: s.confirming.busy(), ..Look::default() };
    let foot = row()
        .w_full()
        .gap(8.0)
        .child(spacer().key("space"))
        .child(ui::button("confirm/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_top))
        .child(ui::button("confirm/go", asked.does, Kind::Danger, look).on_press(move |s: &mut State, _: &mut Tx| go(s, &go_on)));
    let why = s.confirming.error.as_deref().map(|why| ui::error_text(why).key("why"));
    let body = std::iter::once(ui::prose(asked.body.clone())).chain(why).collect();
    ui::dialog("confirm", &asked.title, 420.0, body, foot, State::close_top)
}
