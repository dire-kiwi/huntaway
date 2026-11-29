//! Huntaway's wire (docs/plan/05-protocol.md), as the TypeScript server and its clients speak it: Effect RPC's
//! envelopes over NDJSON (`envelope`, `ndjson`), the tagged errors (`errors`), sessions and scopes (`session`), and the
//! types of the methods the Rust server answers (`domain`, `events`, `host`). Every type encodes to the bytes Effect's
//! `Schema` encoding gives: a struct's fields in its schema's order, an optional field left out when absent.

pub mod contracts;
pub mod domain;
pub mod envelope;
pub mod errors;
pub mod events;
pub mod host;
pub mod json;
pub mod ndjson;
pub mod rpc;
pub mod session;
pub mod thread;
