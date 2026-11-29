//! The domain types (packages/contracts/src): what the board's methods take and give.
//!
//! Each struct's fields are in its contract schema's order, which is the order Effect's `Schema` encoding writes them
//! in. A field the schema has as `Schema.optional(…)` is an `Option` left out when `None`; one that is
//! `Schema.optional(Schema.NullOr(…))` is an `Option<Option<…>>`, so that absent and `null` stay apart. Numbers the
//! schema has as `Schema.Finite` are written as JavaScript writes them (`1`, not `1.0`): see [`js_number`].

pub mod approval;
pub mod host_settings;
pub mod pen;
pub mod profile;
pub mod project;
pub mod snapshot;
pub mod task;
pub mod usage;

pub use approval::Approval;
pub use host_settings::{HostSettings, TerminalTool};
pub use pen::Pen;
pub use profile::{AgentConfig, Profile};
pub use project::{Project, ProjectsGet, ProjectsList, Reviewer};
pub use snapshot::BoardSnapshot;
pub use task::{Steer, Task, TaskFilter, TasksGet, TasksList};
pub use usage::{Usage, UsageAccount, UsageLimit};

/// `Schema.Finite` numbers as JavaScript's `JSON.stringify` writes them: a whole number without a fraction (`3`, where
/// serde would write `3.0`), anything else as the shortest text that reads back the same.
pub mod js_number {
    use serde::{Deserialize, Deserializer, Serializer};

    /// The largest whole number written without an exponent (`JSON.stringify(1e21)` is `"1e+21"`).
    const WHOLE_LIMIT: f64 = 1e21;

    pub fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        if v.fract() == 0.0 && v.abs() < WHOLE_LIMIT {
            if v.abs() <= i64::MAX as f64 {
                // -0 is written as 0, as JavaScript does.
                return s.serialize_i64(*v as i64);
            }
            return s.serialize_u64(*v as u64);
        }
        s.serialize_f64(*v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        f64::deserialize(d)
    }

    /// The same for an `Option<f64>` (`Schema.NullOr(Schema.Finite)`).
    pub mod option {
        use serde::{Deserialize, Deserializer, Serializer};

        pub fn serialize<S: Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
            match v {
                Some(v) => super::serialize(v, s),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
            Option::<f64>::deserialize(d)
        }
    }
}

/// `Schema.optional(Schema.NullOr(…))`: an absent key is `None`, `null` is `Some(None)`. Use with
/// `#[serde(default, deserialize_with = "nullable::deserialize", skip_serializing_if = "Option::is_none")]`.
pub mod nullable {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(d).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use serde::Serialize;

    #[derive(Serialize)]
    struct N(#[serde(with = "super::js_number")] f64);

    #[test]
    fn numbers_as_javascript_writes_them() {
        let text = |v: f64| serde_json::to_string(&N(v)).unwrap();
        assert_eq!(text(1.0), "1");
        assert_eq!(text(-0.0), "0");
        assert_eq!(text(0.5), "0.5");
        assert_eq!(text(1.25), "1.25");
        assert_eq!(text(12345678.0), "12345678");
        assert_eq!(text(0.1 + 0.2), "0.30000000000000004");
    }
}
