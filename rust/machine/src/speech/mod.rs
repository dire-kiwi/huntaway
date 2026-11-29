//! Dictation on this host (HE-89; apps/server/src/speech, docs/plan/06-server.md, Speech): the models it can download
//! ([`catalog`]), which of them it has under `<data>/speech/models/`, the one it uses (the `speech_model` setting), and
//! transcribing a recording with it ([`Speech`]), by transcribe.cpp in a process of its own ([`SpeechEngine`], over
//! the `huntaway-speech-worker` binary).
//!
//! - [`types`]: what `speech.*` answers, field for field as packages/contracts/src/speech.ts.
//! - [`catalog`]: the five models, each pinned to a Hugging Face revision with its size and SHA-256.
//! - [`engine`]: the [`Engine`] trait (what tests replace) and [`SpeechEngine`], the worker's process.
//! - [`http`]: the [`Http`] trait a model is downloaded through, and [`ReqwestHttp`].
//! - [`service`]: [`Speech`], the area's service.
//!
//! The audio's plain functions and the worker's protocol are `huntaway_speech_worker::{audio, protocol}`, re-exported
//! here.

pub mod catalog;
pub mod engine;
pub mod http;
pub mod service;
pub mod types;

pub use catalog::{CatalogModel, catalog, model_url};
pub use engine::{Engine, SpeechEngine};
pub use http::{Http, HttpResponse, ReqwestHttp};
pub use huntaway_speech_worker::{audio, protocol};
pub use service::{Fail, Speech};
pub use types::*;
