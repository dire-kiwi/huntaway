use rune::{Cx, El, col};

use crate::state::State;

#[derive(Default)]
pub struct Ui {}

pub fn view(_s: &State, _cx: &mut Cx<State>) -> El {
    col()
}
