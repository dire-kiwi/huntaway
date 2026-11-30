//! Huntaway's speech engine (HE-89; apps/server/src/speech-worker.ts and speech/{audio,workerProtocol}.ts): the server
//! starts the `huntaway-speech-worker` binary when a dictation needs it and talks to it over its stdio, one JSON value
//! a line each way ([`protocol`]). transcribe.cpp runs native code, which can crash: there that ends the worker, not the
//! server.
//!
//! This library is the part the server shares with the worker: [`protocol`] and [`audio`] (the PCM a dictation sends,
//! as plain functions). The binary (`src/main.rs`) loads transcribe.cpp itself.

pub mod audio;
pub mod protocol;
