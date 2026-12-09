//! What on the board moves with time alone, and the clock that draws it again (`useClock`): how long an agent has
//! worked and a usage limit's countdown each second, and the "5m ago"s and the reminders coming due with the minutes.

use std::time::Duration;

use gpui::{Context, Task};

use super::TaskBoard;
use crate::app::AppState;

/// The seconds between two draws while nothing on the board counts seconds.
const SLOW: u32 = 30;

/// Draws the board again as its times move on, for as long as the task is kept.
pub fn start(cx: &mut Context<TaskBoard>) -> Task<()> {
    cx.spawn(async move |board, cx| {
        let mut waited = 0;
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            waited += 1;
            let drawn = board.update(cx, |b, cx| {
                let app = b.app.read(cx);
                // A screenshot's clock stands still.
                let due = app.fixed_now.is_none() && (waited >= SLOW || counts_seconds(app));
                if due {
                    cx.notify();
                }
                due
            });
            match drawn {
                Ok(true) => waited = 0,
                Ok(false) => {}
                Err(_) => return,
            }
        }
    })
}

/// An agent at work says for how long, and a task waiting for its usage limit how long that still is.
fn counts_seconds(app: &AppState) -> bool {
    app.board
        .tasks
        .values()
        .any(|t| t.running && t.run_started_at.is_some() || crate::model::limit_queued(t))
}
