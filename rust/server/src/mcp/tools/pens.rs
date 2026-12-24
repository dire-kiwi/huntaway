//! The tools about the board's pens.

use rusqlite::Connection;
use serde_json::{Value, json};

use super::reach::{Reach, pick_one};
use super::{agent, given, look};
use crate::app::App;
use crate::contract::types::{NewPen, Pen, PenPatch, Profile, TaskFilter};
use crate::mcp::{Caller, Told, missing, no};
use crate::tasks::{pens, repo};
use crate::{profiles, projects};

fn told(app: &App, c: &Connection, p: &Pen, index: usize, board: &Profile) -> Told<Value> {
    let named = projects::repo::of_profile(c, &board.id)?;
    let tasks = repo::list(c, &TaskFilter::ByProfile { profile_id: board.id.clone(), include_assistant: None })?;
    let tasks = tasks.iter().filter(|t| t.pen_id.as_ref() == Some(&p.id)).map(|t| {
        let project = named.iter().find(|x| Some(&x.id) == t.project_id.as_ref()).map(|x| &x.name);
        json!({"key": t.key, "id": t.id, "title": t.title, "status": t.status, "project": project})
    });
    Ok(json!({
        "id": p.id,
        "name": p.name,
        "active": p.active,
        "color": p.color,
        "index": index,
        "thread": p.thread_id,
        "profile": board.name,
        "host": app.identity.host_name,
        "tasks": tasks.collect::<Vec<_>>(),
    }))
}
fn shown(app: &App, p: &Pen) -> Told<Value> {
    look(app, |c| {
        let board = profiles::get(c, &p.profile_id)?.ok_or_else(|| missing("profile"))?;
        let index = pens::of_profile(c, &board.id)?.iter().position(|x| x.id == p.id).unwrap_or(0);
        told(app, c, p, index, &board)
    })
}
fn meant(app: &App, caller: &Caller, args: &Value) -> Told<Pen> {
    let name = args["pen"].as_str().unwrap_or_default();
    look(app, |c| {
        let boards = Reach::of(c, app, caller).pick_boards(given(args, "profile"))?;
        if let Some(pen) = pens::get(c, name)?.filter(|p| boards.iter().any(|b| b.id == p.profile_id)) {
            return Ok(pen);
        }
        let mut found = vec![];
        for b in boards {
            found.extend(pens::by_name(c, &b.id, name)?.map(|p| (b, p)));
        }
        pick_one(caller, &format!("pen {name}"), found, |on| format!("pen {name} is on more than one profile's board: pass profile (one of {})", on.join(", ")))
    })
}

pub fn list(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    look(app, |c| {
        let mut out = vec![];
        for b in Reach::of(c, app, caller).own_boards(given(args, "profile"))? {
            for (i, p) in pens::of_profile(c, &b.id)?.iter().enumerate() {
                out.push(told(app, c, p, i, &b)?);
            }
        }
        Ok(out.into())
    })
}
pub fn create(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let boards = look(app, |c| Reach::of(c, app, caller).own_boards(given(args, "profile")))?;
    let board = boards.into_iter().next().ok_or_else(|| missing("your profile's board"))?;
    let color = serde_json::from_value(args["color"].clone()).ok();
    let new = NewPen { profile_id: board.id, name: args["name"].as_str().unwrap_or_default().into(), active: args["active"].as_bool(), color: color.map(Some) };
    shown(app, &pens::create(app, &new)?)
}
pub async fn update(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let pen = meant(app, caller, args)?;
    let patch = PenPatch {
        name: args["name"].as_str().map(str::to_owned),
        active: args["active"].as_bool(),
        color: serde_json::from_value(args["color"].clone()).ok(),
        index: args["index"].as_f64().map(|n| n as i64),
    };
    shown(app, &pens::update(app, &pen.id, &patch).await?)
}
pub async fn delete(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let pen = meant(app, caller, args)?;
    if caller.task().is_some_and(|t| pen.thread_id.as_ref() == Some(&t.id)) {
        return Err(no("a pen's own thread can't delete its pen: the user can, from the board or the pens thread"));
    }
    let left = pens::delete(app, &pen.id, agent(caller)).await?;
    Ok(json!({"deleted": pen.name, "tasks_left_in_no_pen": left.len()}))
}
