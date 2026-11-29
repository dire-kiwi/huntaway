//! Huntaway's wire (docs/plan/05-protocol.md), as the TypeScript server and its clients speak it: Effect RPC's
//! envelopes over NDJSON (`envelope`, `ndjson`), the tagged errors (`errors`), sessions and scopes (`session`), and the
//! domain types of the methods the Rust server answers (`domain`, `events`). Every type encodes to the bytes Effect's
//! `Schema` encoding gives: a struct's fields in its schema's order, an optional field left out when absent.

pub mod domain;
pub mod errors;
