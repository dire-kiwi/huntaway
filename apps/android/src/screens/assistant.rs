use rune::{Cx, El, col};

use crate::state::State;

#[derive(Default)]
pub struct Ui {}

pub fn view(_s: &State, _cx: &mut Cx<State>) -> El {
    col()
}

/// The assistant's task in the shown profile, once known.
pub fn thread(_s: &State) -> Option<crate::state::TaskRef> {
    None
}
