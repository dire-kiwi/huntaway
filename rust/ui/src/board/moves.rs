//! Moving tasks on a board (taskBoard/useBoardDrops.ts' `dropTask`, useBoardMenus.tsx's `complete`): a card or row
//! dropped in a column, a cell of a pen's row or a section of the list, and its menu's columns and resolutions. Each
//! asks first what it would leave behind ([`super::move_ask`]): the agent's unfinished todo list, then, into Done, work
//! that isn't merged, and for another resolution the tasks merging into it or landing after it.

use gpui::{AnyElement, Context};
use huntaway_protocol::domain::{Resolution, Status};
use serde_json::json;

use super::TaskBoard;
use super::move_ask::{self, Asking};
use crate::model::{self, HTask, SortKey};

/// A move on its way: what it asks before it's made may hold it.
pub struct Move {
    task: HTask,
    status: Status,
    position: f64,
    /// The other tasks of the column that make room for it.
    moves: Vec<(String, f64)>,
    /// What its menu completes it as; none for a drop, which the host takes as done.
    resolution: Option<Resolution>,
    /// When it's done from now on, if it comes out of the archive.
    done_at: Option<String>,
    /// Its unfinished todo list was let go.
    todos_override: bool,
}

impl TaskBoard {
    /// Moves `task` into column `status` before task `before`, or after its last task shown (`dropTask`).
    pub fn drop_task(
        &mut self,
        task: HTask,
        status: Status,
        before: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let id = task.id.clone();
        if before.as_deref() == Some(id.as_str()) {
            return;
        }
        let now = self.app.read(cx).now();
        let unarchive = status == Status::Done && model::is_archived(&task, now);
        let sort = self.sort(cx);
        if sort != SortKey::Manual && task.status == status && !unarchive {
            return;
        }
        let tasks = self.tasks(cx);
        let col: Vec<(String, f64)> = tasks
            .column(status)
            .iter()
            .filter(|t| t.id != id)
            .map(|t| (t.id.clone(), t.position))
            .collect();
        let last = tasks
            .cards(status)
            .into_iter()
            .rev()
            .find(|t| t.id != id)
            .cloned();
        let idx = if sort != SortKey::Manual {
            None
        } else if let Some(b) = &before {
            col.iter().position(|(i, _)| i == b)
        } else {
            last.and_then(|l| col.iter().position(|(i, _)| *i == l.id).map(|i| i + 1))
        };
        let (position, moves) = model::drop_position(&col, idx.unwrap_or(col.len()));
        if task.status == status && task.position == position && moves.is_empty() && !unarchive {
            return;
        }
        self.ask_todos(
            Move {
                task,
                status,
                position,
                moves,
                resolution: None,
                done_at: unarchive.then(|| model::iso_of(now)),
                todos_override: false,
            },
            cx,
        );
    }

    /// Moves a task to the end of Done with `resolution` (`complete`); one already done keeps its place.
    pub(super) fn complete(&mut self, id: &str, resolution: Resolution, cx: &mut Context<Self>) {
        let Some(task) = self.task(id, cx) else {
            return;
        };
        let now = self.app.read(cx).now();
        let unarchive = model::is_archived(&task, now);
        let stays = task.status == Status::Done && !unarchive;
        if stays && task.resolution == Some(resolution) {
            return;
        }
        let tasks = self.tasks(cx);
        let last = tasks.column(Status::Done).iter().rfind(|t| t.id != id);
        let position = if stays {
            task.position
        } else {
            last.map_or(0., |t| t.position) + 1.
        };
        self.ask_todos(
            Move {
                task,
                status: Status::Done,
                position,
                moves: vec![],
                resolution: Some(resolution),
                done_at: unarchive.then(|| model::iso_of(now)),
                todos_override: false,
            },
            cx,
        );
    }

    /// Leaving In progress with its todo list unfinished is asked about (`confirmTodos`).
    fn ask_todos(&mut self, m: Move, cx: &mut Context<Self>) {
        let items = move_ask::held_todos(&m.task, m.status);
        if items.is_empty() {
            self.ask_done(m, cx);
        } else {
            let ask = Asking::Todos {
                to: m.status,
                items,
            };
            self.ask(m, ask, cx);
        }
    }

    /// Into Done, what it leaves behind is asked about (`confirmDone`).
    fn ask_done(&mut self, m: Move, cx: &mut Context<Self>) {
        if m.status != Status::Done || m.task.status == Status::Done {
            self.commit(m, cx);
            return;
        }
        let (incoming, levels) = move_ask::left_behind(&self.app.read(cx).board, &m.task);
        let as_ = match m.resolution.unwrap_or(Resolution::Done) {
            Resolution::Done => None,
            Resolution::NotDone => Some("not done"),
            Resolution::WontFix => Some("won't fix"),
        };
        if let Some(as_) = as_ {
            if incoming.is_empty() && levels.is_empty() {
                self.commit(m, cx);
            } else {
                let ask = Asking::Closing {
                    as_,
                    incoming,
                    levels,
                };
                self.ask(m, ask, cx);
            }
            return;
        }
        if !move_ask::checks_unmerged(&m.task) {
            self.commit(m, cx);
            return;
        }
        let (host, payload) = (m.task.host_id.to_string(), json!({ "id": m.task.id }));
        let check = self
            .app
            .update(cx, |a, cx| a.call(&host, "tasks.unmerged", payload, cx));
        // The board is kept until the host answers: one left meanwhile still makes the move.
        let board = cx.entity();
        cx.spawn(async move |_, cx| {
            // A check that fails doesn't stop the move.
            let unmerged = check
                .await
                .is_ok_and(|v| v["unmerged"].as_bool().unwrap_or(false));
            board.update(cx, |b, cx| {
                if unmerged {
                    b.ask(m, Asking::Unmerged { incoming, levels }, cx);
                } else {
                    b.commit(m, cx);
                }
            });
        })
        .detach();
    }

    /// Asks; a move asked about before this one and not answered doesn't happen.
    fn ask(&mut self, m: Move, ask: Asking, cx: &mut Context<Self>) {
        self.asking = Some((m, ask));
        cx.notify();
    }

    fn answer_move(&mut self, go: bool, cx: &mut Context<Self>) {
        let Some((mut m, ask)) = self.asking.take() else {
            return;
        };
        cx.notify();
        match ask {
            _ if !go => {}
            Asking::Todos { .. } => {
                m.todos_override = true;
                self.ask_done(m, cx);
            }
            _ => self.commit(m, cx),
        }
    }

    /// The question of the move being asked about, over the board.
    pub(super) fn move_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (m, ask) = self.asking.as_ref()?;
        let this = cx.entity().downgrade();
        let board = &self.app.read(cx).board;
        Some(move_ask::dialog(&m.task, ask, board, move |go, cx| {
            let _ = this.update(cx, |b, cx| b.answer_move(go, cx));
        }))
    }

    /// Makes the move: shown at once, and put back if the host refuses, which the board then says.
    fn commit(&mut self, m: Move, cx: &mut Context<Self>) {
        let Move { task, status, .. } = &m;
        let mut patch = json!({ "status": status.as_str(), "position": m.position });
        if let Some(r) = m.resolution {
            patch["resolution"] = json!(r);
        }
        if m.todos_override {
            patch["todos_override"] = json!(true);
        }
        if let Some(at) = &m.done_at {
            patch["done_at"] = json!(at);
        }
        self.drop_err = None;
        let host = task.host_id.to_string();
        // Each on its own host: a board may show several hosts' tasks.
        let others: Vec<(String, String, f64)> = {
            let all = &self.app.read(cx).board.tasks;
            m.moves
                .iter()
                .filter_map(|(id, p)| Some((all.get(id)?.host_id.to_string(), id.clone(), *p)))
                .collect()
        };
        let mut runs = vec![
            self.app
                .update(cx, |a, cx| a.move_task(&host, &task.id, patch, cx)),
        ];
        for (host, id, p) in others {
            runs.push(self.app.update(cx, |a, cx| {
                a.move_task(&host, &id, json!({ "position": p }), cx)
            }));
        }
        // Moving a fresh task into In progress starts its agent with the empty message.
        let app = self.app.read(cx);
        let can_run = app
            .board
            .hosts
            .iter()
            .find(|h| *h.id == *task.host_id)
            .is_some_and(|h| h.connected && h.agents != Some(false));
        let starts = *status == Status::InProgress
            && task.status != Status::InProgress
            && task.session_id.is_none()
            && !task.running
            && can_run
            && app.client.is_some();
        let id = task.id.clone();
        let app = self.app.clone();
        cx.spawn(async move |this, cx| {
            let mut failed = None;
            for r in runs {
                if let Err(e) = r.await {
                    failed = Some(e);
                }
            }
            if failed.is_none() && starts {
                let send = cx.update(|cx| {
                    app.update(cx, |a, cx| {
                        a.call(&host, "tasks.send", json!({"id": id, "text": ""}), cx)
                    })
                });
                if let Err(e) = send.await {
                    failed = Some(e);
                }
            }
            if let Some(e) = failed {
                let _ = this.update(cx, |b, cx| {
                    b.drop_err = Some(e);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
