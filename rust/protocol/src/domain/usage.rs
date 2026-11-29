//! An agent config's subscription usage (packages/contracts/src/usage.ts). Kept in memory, not in the database.

use serde::{Deserialize, Serialize};

use super::js_number;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageLimit {
    pub id: String,
    pub label: String,
    #[serde(with = "js_number")]
    pub percent: f64,
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageAccount {
    pub name: String,
    pub limits: Vec<UsageLimit>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub config_id: String,
    pub limits: Vec<UsageLimit>,
    pub plan: Option<String>,
    pub updated_at: Option<String>,
    pub error: Option<String>,
    pub out_until: Option<String>,
    pub accounts: Option<Vec<UsageAccount>>,
}

impl Usage {
    /// What is known of a config before its usage was ever fetched.
    pub fn empty(config_id: &str) -> Usage {
        Usage {
            config_id: config_id.to_owned(),
            limits: vec![],
            plan: None,
            updated_at: None,
            error: None,
            out_until: None,
            accounts: None,
        }
    }
}
