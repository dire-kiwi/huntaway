//! The board's pen tools (mcp/tools/pens.ts; HE-108): `list_pens`, `create_pen`, `update_pen`, `delete_pen`, over the
//! pens area.

use std::collections::HashMap;
use std::sync::Arc;

use huntaway_board::wire;
use huntaway_protocol::contracts::{NewPen, Pen, PenPatch};
use huntaway_store::rows::profile::ProfileRow;
use huntaway_store::rows::{pen as pen_rows, project as project_rows, task as task_rows};
use serde_json::{Map, Value, json};

use super::common::{agent, given, str_arg, told};
use super::{Board, object, tool};
use crate::servers::RegisteredTool;
use crate::tool::{Caller, ToolError};

fn store(e: impl std::fmt::Display) -> ToolError {
    super::common::store_told(e)
}

impl Board {
    /// A pen as the pen tools return it: with its place among the profile's tabs, and its tasks.
    fn pen_json(
        &self,
        p: &Pen,
        index: usize,
        board: &ProfileRow,
    ) -> Result<Map<String, Value>, ToolError> {
        let (names, in_pen) = self.db.read(|c| -> Result<_, ToolError> {
            let names: HashMap<String, String> = project_rows::list(c, &board.id)
                .map_err(store)?
                .into_iter()
                .map(|x| (x.id, x.name))
                .collect();
            let rows: Vec<_> = task_rows::of_profile(c, &board.id, false)
                .map_err(store)?
                .into_iter()
                .filter(|t| t.pen_id.as_deref() == Some(p.id.as_str()))
                .collect();
            Ok((names, wire::tasks(c, rows).map_err(told)?))
        })?;
        let tasks: Vec<Value> = in_pen
            .iter()
            .map(|t| {
                json!({
                    "key": t.key,
                    "id": t.id,
                    "title": t.title,
                    "status": t.status,
                    "project": t.project_id.as_ref().and_then(|p| names.get(p)),
                })
            })
            .collect();
        let mut o = Map::new();
        o.insert("id".into(), json!(p.id));
        o.insert("name".into(), json!(p.name));
        o.insert("active".into(), json!(p.active));
        o.insert("color".into(), json!(p.color));
        o.insert("index".into(), json!(index));
        o.insert("thread".into(), json!(p.thread_id));
        o.insert("profile".into(), json!(board.name));
        o.insert("host".into(), json!(self.reach.host_name));
        o.insert("tasks".into(), Value::Array(tasks));
        Ok(o)
    }

    fn pens_of(&self, profile: &str) -> Result<Vec<Pen>, ToolError> {
        self.db.read(|c| wire::pens_of(c, profile).map_err(told))
    }

    /// A pen as the tools show it, with its place among its profile's tabs.
    fn shown(&self, p: &Pen) -> Result<Value, ToolError> {
        let board = self
            .reach
            .profile(&p.profile_id)?
            .ok_or_else(|| ToolError::not_found("profile"))?;
        let index = self
            .pens_of(&p.profile_id)?
            .iter()
            .position(|x| x.id == p.id)
            .map(|i| i as i64)
            .unwrap_or(-1);
        let mut o = self.pen_json(p, 0, &board)?;
        o.insert("index".into(), json!(index));
        Ok(object(o))
    }

    /// The pen a call names: its id, or its name on the caller's boards (its own first).
    fn resolve_pen(
        &self,
        caller: &Caller,
        r: &str,
        profile: Option<&str>,
    ) -> Result<Pen, ToolError> {
        let boards = self.reach.pick_boards(caller, profile)?;
        let by_id = self.db.read(|c| -> Result<Option<Pen>, ToolError> {
            pen_rows::get(c, r)
                .map_err(store)?
                .map(|row| wire::wire_pen(&row).map_err(told))
                .transpose()
        })?;
        if let Some(p) = by_id
            && boards.iter().any(|b| b.id == p.profile_id)
        {
            return Ok(p);
        }
        let mut found: Vec<(ProfileRow, Pen)> = vec![];
        for b in boards {
            let p = self.db.read(|c| -> Result<Option<Pen>, ToolError> {
                pen_rows::by_name(c, &b.id, r)
                    .map_err(store)?
                    .map(|row| wire::wire_pen(&row).map_err(told))
                    .transpose()
            })?;
            if let Some(p) = p {
                found.push((b, p));
            }
        }
        if let Some(i) = found
            .iter()
            .position(|(b, _)| caller.profile.id.as_deref() == Some(b.id.as_str()))
        {
            return Ok(found.swap_remove(i).1);
        }
        match found.len() {
            0 => Err(ToolError::not_found(format!("pen {r}"))),
            1 => Ok(found.remove(0).1),
            _ => Err(ToolError::other(format!(
                "pen {r} is on more than one profile's board: pass profile (one of {})",
                found
                    .iter()
                    .map(|(b, _)| b.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, ToolError> {
    serde_json::from_value(v).map_err(|e| ToolError::defect(format!("Error: {e}")))
}

/// The pen tools' handlers.
pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![
        tool(board, "list_pens", false, |b, args, caller| async move {
            let mut out = vec![];
            for board in b
                .reach
                .own_boards(&caller, given(&args, "profile").as_deref())?
            {
                for (i, p) in b.pens_of(&board.id)?.iter().enumerate() {
                    out.push(object(b.pen_json(p, i, &board)?));
                }
            }
            Ok(Value::Array(out))
        }),
        tool(board, "create_pen", false, |b, args, caller| async move {
            let Some(board) = b
                .reach
                .own_boards(&caller, given(&args, "profile").as_deref())?
                .into_iter()
                .next()
            else {
                return Err(ToolError::not_found("your profile's board"));
            };
            let mut input = Map::new();
            input.insert("profile_id".into(), json!(board.id));
            input.insert("name".into(), json!(str_arg(&args, "name").unwrap_or("")));
            for k in ["active", "color"] {
                if let Some(v) = args.get(k) {
                    input.insert(k.into(), v.clone());
                }
            }
            let new: NewPen = decode(Value::Object(input))?;
            let made = b.areas.pens_create(&new).map_err(told)?;
            b.shown(&made)
        }),
        tool(board, "update_pen", false, |b, args, caller| async move {
            let p = b.resolve_pen(
                &caller,
                str_arg(&args, "pen").unwrap_or(""),
                given(&args, "profile").as_deref(),
            )?;
            let mut patch = Map::new();
            for k in ["name", "active", "color", "index"] {
                if let Some(v) = args.get(k) {
                    patch.insert(k.into(), v.clone());
                }
            }
            let patch: PenPatch = decode(Value::Object(patch))?;
            let updated = b.areas.pens_update(&p.id, &patch).await.map_err(told)?;
            b.shown(&updated)
        }),
        tool(board, "delete_pen", false, |b, args, caller| async move {
            let p = b.resolve_pen(
                &caller,
                str_arg(&args, "pen").unwrap_or(""),
                given(&args, "profile").as_deref(),
            )?;
            if caller
                .task
                .as_ref()
                .is_some_and(|t| p.thread_id.as_deref() == Some(t.id.as_str()))
            {
                return Err(ToolError::other(
                    "a pen's own thread can't delete its pen: the user can, from the board or the pens thread",
                ));
            }
            let left = b
                .areas
                .pens_delete(&p.id, &agent(&caller))
                .await
                .map_err(told)?;
            Ok(json!({ "deleted": p.name, "tasks_left_in_no_pen": left.len() }))
        }),
    ]
}
