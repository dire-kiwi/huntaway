//! The Tokens tab (settings/TokenStats.tsx): where agents' tokens go, on which models, and what reviews find.
//!
//! The page makes one [`TokenStats`] (`TokenStats::new(app, tip, cx)`: the page's state, to open a task, and the
//! page's [`Tip`] for the charts' tooltips) and gives it the tab's data on each draw with [`TokenStats::set_data`]
//! (`None` until the first read; the last data while a new one is read; `project` is the project filter: "all", a
//! project's id, or `model::SCRATCH`). It draws everything under the filter row (TokenStats' fragment, as one column
//! with `gap 24px`); the page draws the notes paragraph after it.

use std::rc::Rc;

use gpui::{Context, Entity, IntoElement, ParentElement, Render, Window, div};

use super::chart::Tip;
use super::tokens_data::TokenData;
use crate::app::AppState;

pub struct TokenStats {
    pub app: Entity<AppState>,
    pub tip: Entity<Tip>,
    data: Option<Rc<TokenData>>,
    project: String,
}

impl TokenStats {
    pub fn new(app: Entity<AppState>, tip: Entity<Tip>, _cx: &mut Context<Self>) -> Self {
        Self {
            app,
            tip,
            data: None,
            project: "all".into(),
        }
    }

    pub fn set_data(
        &mut self,
        data: Option<Rc<TokenData>>,
        project: String,
        cx: &mut Context<Self>,
    ) {
        let same = self.project == project
            && match (&self.data, &data) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
        if !same {
            self.data = data;
            self.project = project;
            cx.notify();
        }
    }
}

impl Render for TokenStats {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child("Tokens")
    }
}
