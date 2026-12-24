//! The tasks' pull requests.

use crate::app::App;
use crate::contract::types::Project;
use crate::error::Res;

/// Looks for the pull request its agent may have opened for a task.
pub fn find_later(_app: &App, _task: &str) {}

/// Fills in the previews of the pull requests once the project says where they are.
pub fn follow_previews(_app: &App, _before: &Project, _after: &Project) -> Res<()> {
    Ok(())
}
