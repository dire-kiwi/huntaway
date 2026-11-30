//! A message the user sends a task's agent (apps/server/src/permissions/UserMessages.ts: the board's `tasks.send`, and
//! a suggestions card's Send the message): sent with the runs area's send, and then, for one that says something, it
//! answers the questions the agent asked ([`Questions`]) and skips its permission prompts ([`Permissions::skip_for`]),
//! so that it reads the message now. One queued for after the agent's turn (HE-113) leaves its prompts be.

use std::sync::Arc;

use huntaway_board::Fail;
use huntaway_protocol::contracts::Task;

use super::questions::{Questions, Settled};
use super::{Permissions, RunLink};

/// `/output-style …` as the board takes it (runs/queue.ts `outputStyleCommand`): its name and what follows its line.
pub fn output_style_command(text: &str) -> Option<(String, String)> {
    let t = text.trim();
    let (line, rest) = match t.find('\n') {
        Some(end) => (&t[..end], t[end + 1..].trim()),
        None => (t, ""),
    };
    let after = line.strip_prefix("/output-style")?;
    if !after.is_empty() && !after.starts_with(char::is_whitespace) {
        return None;
    }
    Some((after.trim().to_owned(), rest.to_owned()))
}

/// Whether the user's `text` reaches the agent as a message, so it answers the agent's questions and skips its
/// permission prompts: anything but blank text or an `/output-style` with nothing after it, which the board takes.
pub fn reaches_agent(text: &str) -> bool {
    match output_style_command(text) {
        None => !text.trim().is_empty(),
        Some((_, rest)) => !rest.is_empty(),
    }
}

/// The user's messages to agents.
pub struct UserMessages {
    pub link: Arc<dyn RunLink>,
    pub questions: Arc<Questions>,
    pub permissions: Arc<Permissions>,
}

impl UserMessages {
    /// Sends `text` to `task`'s agent as the user's message (with `queue`, once its turn is over); the task as it is
    /// after.
    pub async fn send(&self, task: &str, text: &str, queue: bool) -> Result<Task, Fail> {
        let sent = self.link.send(task, text, queue).await?;
        // A board command the agent never sees (HE-102: `/output-style`) answers nothing.
        if reaches_agent(text) {
            self.questions.settle(task, Settled::Replied)?;
            if !queue {
                self.permissions.skip_for(task)?;
            }
        }
        Ok(sent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_reaches_the_agent() {
        assert!(!reaches_agent("  "));
        assert!(!reaches_agent("/output-style Explanatory"));
        assert!(!reaches_agent("/output-style"));
        assert!(reaches_agent(
            "/output-style Explanatory\n\nAttached files:\n- a.png"
        ));
        assert!(reaches_agent("/output-styles"));
        assert!(reaches_agent("hello"));
    }
}
