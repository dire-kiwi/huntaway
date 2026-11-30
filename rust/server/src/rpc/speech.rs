//! `speech.*` (apps/server/src/rpc/speech.ts; HE-89, dictation): reading the status is `read`, transcribing `operate`
//! (it is typing a message); a download, a removal and the choice of model change what the host has installed, so
//! they are `admin`. Each change answers with the new status; a download goes on in the background, and
//! `speech.status` says how far it has got.
//!
//! The area is `huntaway_machine::speech`. Its service is made the first time a data folder's server is asked (one per
//! data folder, so tests' servers each have their own) until the composition root gives `Server` its services. The
//! worker is `$HUNTAWAY_SPEECH_WORKER`, else `huntaway-speech-worker` beside this server's binary.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use huntaway_machine::speech::{
    Fail, ReqwestHttp, Speech, SpeechEngine, SpeechModelPayload, SpeechTranscribePayload, catalog,
};
use huntaway_protocol::session::Scope;
use serde::Serialize;

use super::{Registry, Reply, Server, die, fail, success};

/// The worker binary: `$HUNTAWAY_SPEECH_WORKER`, else beside this server's.
fn worker_program() -> PathBuf {
    if let Some(p) = std::env::var_os("HUNTAWAY_SPEECH_WORKER").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("huntaway-speech-worker")))
        .unwrap_or_else(|| PathBuf::from("huntaway-speech-worker"))
}

/// The server's `Speech`, made once per data folder.
fn speech(server: &Server) -> Arc<Speech> {
    static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Speech>>>> = OnceLock::new();
    let mut all = ALL
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    all.entry(server.config.data_dir.clone())
        .or_insert_with(|| {
            let engine = SpeechEngine::new(worker_program(), vec![], &server.config.platform);
            Speech::new(
                catalog(),
                &server.config.data_dir,
                server.db.clone(),
                Arc::new(engine),
                Arc::new(ReqwestHttp::new()),
            )
        })
        .clone()
}

fn reply<A: Serialize>(result: Result<A, Fail>) -> Reply {
    match result {
        Ok(a) => success(a),
        Err(Fail::Error(e)) => fail(e),
        Err(Fail::Defect(d)) => die(d),
    }
}

pub fn register(r: &mut Registry) {
    r.void("speech.status", Some(Scope::Read), |call| async move {
        reply(speech(&call.server).status())
    });
    r.unary(
        "speech.download",
        Some(Scope::Admin),
        |call, p: SpeechModelPayload| async move {
            reply(speech(&call.server).download(&p.model).await)
        },
    );
    r.void("speech.cancel", Some(Scope::Admin), |call| async move {
        reply(speech(&call.server).cancel().await)
    });
    r.unary(
        "speech.remove",
        Some(Scope::Admin),
        |call, p: SpeechModelPayload| async move { reply(speech(&call.server).remove(&p.model)) },
    );
    r.unary(
        "speech.select",
        Some(Scope::Admin),
        |call, p: SpeechModelPayload| async move { reply(speech(&call.server).select(&p.model)) },
    );
    r.unary(
        "speech.transcribe",
        Some(Scope::Operate),
        |call, p: SpeechTranscribePayload| async move {
            reply(speech(&call.server).transcribe(p.audio).await)
        },
    );
}
