//! Follows the files that Antigravity keeps of its subagents while a run goes on.

use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

use serde_json::Value;

use super::subagents::{Child, Created, Input, Parent, Spawn, Status, beside, closed_line, full_of, is_full, started_lines, step_of, transcripts};

/// How far a file is read.
#[derive(Debug, Default)]
struct Cursor {
    path: Option<String>,
    full: bool,
    offset: u64,
}
impl Cursor {
    fn at(&mut self, candidates: impl IntoIterator<Item = String>) {
        if let Some(path) = candidates.into_iter().find(|p| std::path::Path::new(p).exists()) {
            self.full = is_full(&path);
            self.path = Some(path);
        }
    }
    /// The steps there are since the last time, of whole lines only.
    fn steps(&mut self) -> Vec<(i64, Value)> {
        let Some(path) = &self.path else { return vec![] };
        let mut new = vec![];
        let read = std::fs::File::open(path).and_then(|mut f| f.seek(SeekFrom::Start(self.offset)).and_then(|_| f.read_to_end(&mut new)));
        let Some(end) = new.iter().rposition(|b| *b == b'\n').filter(|_| read.is_ok()) else { return vec![] };
        self.offset += end as u64 + 1;
        String::from_utf8_lossy(&new[..end]).split('\n').filter_map(step_of).collect()
    }
}

#[derive(Debug)]
struct Tracked {
    child: Child,
    /// The file it was said to have.
    hint: Option<String>,
    cursor: Cursor,
    /// Whether it was written to, so that it soon goes on.
    woken: bool,
    notes: u32,
}

/// Which call started which conversation.
pub type Link = (String, String);

#[derive(Debug)]
pub struct Watcher {
    seed: String,
    session: String,
    homes: Vec<String>,
    parent: Parent,
    cursor: Cursor,
    /// Subagents of the file that no call is known for, and calls whose subagent isn't in the file yet.
    unclaimed: Vec<Spawn>,
    unlinked: Vec<(String, String, Input)>,
    messages: Vec<(String, String)>,
    tracked: Vec<Tracked>,
}

impl Watcher {
    pub fn new(seed: &str, session: &str, homes: Vec<String>) -> Self {
        Self {
            seed: seed.into(),
            session: session.into(),
            homes,
            parent: Parent::default(),
            cursor: Cursor::default(),
            unclaimed: vec![],
            unlinked: vec![],
            messages: vec![],
            tracked: vec![],
        }
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.tracked.iter().position(|t| t.child.conversation == id)
    }
    /// Follows a subagent, whose thread on the board is `thread`, and says where it is among them.
    fn track(&mut self, created: Created, thread: &str, parent: (&str, &str), model: Option<String>) -> usize {
        if let Some(at) = self.find(&created.conversation) {
            return at;
        }
        let child = Child::new(&created.conversation, thread, parent, &self.seed, model);
        self.tracked.push(Tracked { child, hint: created.log, cursor: Cursor::default(), woken: false, notes: 0 });
        self.tracked.len() - 1
    }
    fn track_own(&mut self, (created, input): Spawn, thread: Option<&str>, model: Option<String>) -> usize {
        let (session, id) = (self.session.clone(), created.conversation.clone());
        self.track(created, thread.unwrap_or(&id), (&session, &session), model.or(input.model))
    }

    /// Reads what is new in the run's own conversation.
    fn read_parent(&mut self) {
        if self.cursor.path.is_none() {
            self.cursor.at(transcripts(&self.session, &self.homes));
        }
        for step in self.cursor.steps() {
            self.parent.step(&step, self.cursor.full, &mut self.unclaimed, &mut self.messages);
        }
    }
    fn steps_of(&mut self, at: usize) -> Vec<(i64, Value)> {
        let t = &self.tracked[at];
        if t.cursor.path.is_none() || !(t.cursor.full || t.cursor.offset > 0) {
            let near = self.cursor.path.as_ref().map(|p| beside(p, &t.child.conversation)).unwrap_or_default();
            let all: Vec<String> = t.hint.iter().cloned().chain(near).chain(transcripts(&t.child.conversation, &self.homes)).collect();
            let full = all.iter().filter_map(|p| if is_full(p) { Some(p.clone()) } else { full_of(p) });
            let cut = all.iter().filter(|p| !is_full(p)).cloned();
            let candidates: Vec<String> = full.chain(cut).collect();
            self.tracked[at].cursor.at(candidates);
        }
        self.tracked[at].cursor.steps()
    }

    /// Reads what a conversation that is gone on with holds already, so that it isn't said again.
    pub fn skip_existing(&mut self) {
        self.read_parent();
        self.messages.clear();
        for spawn in std::mem::take(&mut self.unclaimed) {
            self.track_own(spawn, None, None);
        }
        let mut at = 0;
        while at < self.tracked.len() {
            self.read(at, &mut vec![]);
            at += 1;
        }
    }

    /// Finds the subagent of a call, by what both say of it; or when nothing can tell them apart, the next one.
    fn claim(&mut self, input: &Input, guess: bool) -> Option<Spawn> {
        let fits = |s: &Spawn| if guess { !input.comparable(&s.1) } else { input.comparable(&s.1) && input.matches(&s.1) };
        let at = self.unclaimed.iter().position(fits)?;
        Some(self.unclaimed.remove(at))
    }
    fn link(&mut self, guess: bool, links: &mut Vec<Link>) {
        for (call, thread, input) in std::mem::take(&mut self.unlinked) {
            match self.claim(&input, guess) {
                Some(spawn) => {
                    links.push((call, spawn.0.conversation.clone()));
                    self.track_own(spawn, Some(&thread), input.model);
                }
                None => self.unlinked.push((call, thread, input)),
            }
        }
    }
    /// Follows the subagent that a call started, and gives its conversation if that is known by now. Until it is, the
    /// board knows it as `thread`. Others may be found with it.
    pub fn started(&mut self, call: &str, thread: &str, input: Input) -> (Option<String>, Vec<Link>) {
        self.read_parent();
        let mut others = vec![];
        self.link(false, &mut others);
        let exact = self.claim(&input, false);
        self.link(true, &mut others);
        let found = exact.or_else(|| self.claim(&input, true));
        let Some(spawn) = found else {
            self.unlinked.push((call.into(), thread.into(), input));
            return (None, others);
        };
        let id = spawn.0.conversation.clone();
        self.track_own(spawn, None, input.model);
        (Some(id), others)
    }

    /// Ends subagents, and those that they started.
    fn stop(&mut self, mut roots: Vec<usize>, out: &mut Vec<Value>) {
        let mut next = 0;
        while let Some(&at) = roots.get(next) {
            next += 1;
            let t = &mut self.tracked[at];
            t.woken = false;
            if t.child.status == Status::Running {
                t.child.status = Status::Stopped;
                out.push(closed_line(&t.child.thread));
            }
            let id = t.child.conversation.clone();
            let children: Vec<usize> = self.children(&id).filter(|c| !roots.contains(c)).collect();
            roots.extend(children);
        }
    }
    fn children(&self, id: &str) -> impl Iterator<Item = usize> {
        self.tracked.iter().enumerate().filter(move |(_, t)| t.child.parent_conversation == id).map(|(i, _)| i)
    }

    /// Says what is new of one of them, and of those that it starts meanwhile.
    fn read(&mut self, at: usize, out: &mut Vec<Value>) {
        let steps = self.steps_of(at);
        self.tracked[at].woken &= steps.is_empty();
        let mut begun = vec![];
        for step in steps {
            let t = &mut self.tracked[at];
            let done = t.child.step(&step, t.cursor.full);
            let (thread, conversation) = (t.child.thread.clone(), t.child.conversation.clone());
            out.extend(done.lines);
            for (created, input) in done.spawns {
                let id = created.conversation.clone();
                if self.find(&id).is_none() {
                    out.extend(started_lines(&thread, &id, &input, &format!("{}:sub:{id}", self.seed)));
                    begun.push(self.track(created, &id, (&thread, &conversation), input.model));
                }
            }
            let killed = if done.killed_all { self.children(&conversation).collect() } else { done.killed.iter().filter_map(|id| self.find(id)).collect() };
            self.stop(killed, out);
        }
        for child in begun {
            self.read(child, out);
        }
    }

    /// Says what is new of them all, and which calls' subagents were found.
    pub fn poll(&mut self) -> (Vec<Value>, Vec<Link>) {
        let (mut out, mut links) = (vec![], vec![]);
        self.read_parent();
        self.link(false, &mut links);
        self.link(true, &mut links);
        for (sender, said) in std::mem::take(&mut self.messages) {
            let Some(at) = self.find(&sender) else { continue };
            let t = &mut self.tracked[at];
            if said.is_empty() || t.child.summary.as_ref() == Some(&said) {
                continue;
            }
            t.child.summary = Some(said);
            if t.child.status != Status::Running {
                t.notes += 1;
                out.push(t.child.says(&format!("msg:{}", t.notes)));
            }
        }
        for at in 0..self.tracked.len() {
            self.read(at, &mut out);
        }
        (out, links)
    }

    fn named(&self, id: &str) -> Vec<usize> {
        let is = |t: &Tracked| t.child.conversation == id || t.child.thread == id;
        self.tracked.iter().enumerate().filter(|(_, t)| is(t)).map(|(i, _)| i).collect()
    }
    /// Notes that one was written to.
    pub fn wake(&mut self, id: &str) {
        if let Some(&at) = self.named(id).first() {
            self.tracked[at].woken = true;
        }
    }
    /// Notes that these were ended, or all.
    pub fn killed(&mut self, ids: Option<&[&str]>) -> Vec<Value> {
        let roots = ids.map_or_else(|| (0..self.tracked.len()).collect(), |ids| ids.iter().flat_map(|id| self.named(id)).collect());
        let mut out = vec![];
        self.stop(roots, &mut out);
        out
    }

    /// How long until the files are looked at again, if there is anything to look for. One that is done may go on later.
    pub fn interval(&self) -> Option<Duration> {
        let busy = !self.unlinked.is_empty() || self.tracked.iter().any(|t| t.woken || t.child.status == Status::Running);
        (busy || !self.tracked.is_empty()).then(|| Duration::from_millis(if busy { 200 } else { 1000 }))
    }

    /// Says the last of them, as the run ends.
    pub fn finish(&mut self, failed: bool) -> (Vec<Value>, Vec<Link>) {
        let (mut out, links) = self.poll();
        for t in self.tracked.iter_mut().filter(|t| t.child.status == Status::Running) {
            t.child.status = match &t.child.summary {
                _ if failed => Status::Failed,
                Some(_) => Status::Completed,
                None => Status::Stopped,
            };
            out.push(t.child.says("finish"));
        }
        (out, links)
    }
}

#[cfg(test)]
#[path = "watcher_tests.rs"]
mod tests;
