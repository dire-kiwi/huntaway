//! Fix broken checks (apps/server/src/review/InReview.ts `fixChecks`), up to the message: read the task's pull request
//! now, as its GitHub account, keep how its checks stand on the task, and make the message with its head commit's
//! failed checks and the ends of their logs. Sending it is the runs area's (`Runs.send`); once it's sent, [`sent`]
//! counts those failures as told. The in-review watcher (`InReview.sweep`) is the review area's (R5.4).

use huntaway_prompts::texts::pull_requests::{NewsFailed, fix_checks_message};

use super::pr_watch::PrWatch;
use super::pr_watch::pr::{CheckState, Pr, failed_news};

/// Why Fix broken checks can't be done (`FixChecksRefused`): the wire's `Invalid` (`pr_url`) or `Conflict`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixRefused {
    NotFound,
    NoPullRequest(String),
    Unreadable(String),
    NotOpen(String),
    NothingFailed(String),
}

/// The message to send, and what [`sent`] needs.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub text: String,
    pub key: String,
    pub pr: Pr,
}

pub async fn prepare(prs: &PrWatch, id: &str) -> Result<Prepared, FixRefused> {
    let task = prs.base.reads.task(id).ok_or(FixRefused::NotFound)?;
    let url = task
        .pr_url
        .clone()
        .filter(|u| !super::js::js_trim(u).is_empty())
        .ok_or_else(|| FixRefused::NoPullRequest("this task has no pull request".into()))?;
    let reader = prs.reader_for(&task, &url).map_err(|e| {
        FixRefused::Unreadable(format!("its pull request can't be read: {}", e.reason))
    })?;
    let label = reader.target.label();
    let pr = prs
        .read(&reader)
        .await
        .map_err(|e| FixRefused::Unreadable(format!("{label} couldn't be read: {}", e.reason)))?;
    if pr.state != "open" {
        return Err(FixRefused::NotOpen(format!("{label} is {}", pr.state)));
    }
    prs.record_checks(id, &reader.target, &pr.head, &pr.checks);
    let failed: Vec<_> = pr
        .checks
        .iter()
        .filter(|c| c.state == CheckState::Failed)
        .cloned()
        .collect();
    if failed.is_empty() {
        let pending = pr
            .checks
            .iter()
            .filter(|c| c.state == CheckState::Pending)
            .count();
        let still = if pending > 0 {
            format!(" ({pending} still running)")
        } else {
            String::new()
        };
        return Err(FixRefused::NothingFailed(format!(
            "no checks have failed on {label}'s head commit{still}"
        )));
    }
    let logs = prs.failed_logs(&reader, &failed).await;
    let news: Vec<NewsFailed> = failed_news(&pr.checks)
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect();
    let text = fix_checks_message(pr.number, &pr.url, &pr.head, &news, &logs);
    Ok(Prepared {
        text,
        key: reader.target.key(),
        pr,
    })
}

/// The message was sent: its failures aren't news to the agent any more.
pub fn sent(prs: &PrWatch, id: &str, p: &Prepared) {
    prs.told_failures(id, &p.key, &p.pr);
}
