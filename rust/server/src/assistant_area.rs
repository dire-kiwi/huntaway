//! The assistant area as the composition root builds it (`Main.ts`'s `Assistant`, `Memory`, `Brief`, `Google`,
//! `Connections` and `AssistantHooks` layers; R7.5): `huntaway-assistant`'s services over the server's database,
//! threads, questions and automations. `register` gives the areas above it what they take from it (routines'
//! assistant, the launch's workspace and memory, the turns' commits and the brief) and the assistant what it takes from
//! the runs (its messages).

use std::sync::Arc;

use huntaway_assistant::assistant::brief::Brief;
use huntaway_assistant::assistant::connections::Connections;
use huntaway_assistant::assistant::google::{Google, ReqwestToken};
use huntaway_assistant::assistant::hooks::{Access, Launcher, Turns};
use huntaway_assistant::assistant::memory::{Memory, system_clock};
use huntaway_assistant::assistant::suggestions::Suggestions;
use huntaway_assistant::assistant::{Assistant, BoxFuture, Sender};
use huntaway_board::Fail;
use huntaway_protocol::contracts::Task;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::RunsError;
use huntaway_store::rows::task::MessageSource;

use crate::rpc::Server;
use crate::runs_area::RunsArea;

pub struct AssistantArea {
    pub assistant: Arc<Assistant>,
    pub brief: Arc<Brief>,
    pub google: Arc<Google>,
    pub connections: Arc<Connections>,
    pub suggestions: Arc<Suggestions>,
}

impl AssistantArea {
    pub fn new(server: &Server) -> AssistantArea {
        let memory = Memory::new(
            server.db.clone(),
            &server.config.data_dir,
            server.areas.locks.clone(),
            huntaway_flow::automations::schedule::host_zone(),
            system_clock(),
        );
        let assistant = Assistant::new(
            server.areas.clone(),
            server.identity.host_id.clone(),
            memory,
        );
        let brief = Arc::new(Brief {
            assistant: assistant.clone(),
            automations: server.automations().clone(),
            documents: server.documents.clone(),
        });
        let google = Arc::new(Google {
            assistant: assistant.clone(),
            events: server.events.clone(),
            home: server.config.home.display().to_string(),
            host_name: server.identity.host_name.clone(),
            path: std::env::var("PATH").unwrap_or_default(),
            token: Arc::new(ReqwestToken::default()),
        });
        let connections = Connections::new(
            assistant.clone(),
            google.clone(),
            server.threads.clone(),
            server.questions.clone(),
        );
        let suggestions = Arc::new(Suggestions {
            assistant: assistant.clone(),
            threads: server.threads.clone(),
            before_move: {
                let push = server.push.clone();
                Box::new(move |id, status| push.note_move(id, status))
            },
        });
        AssistantArea {
            suggestions,
            assistant,
            brief,
            google,
            connections,
        }
    }

    /// What the areas above take from the assistant (`AssistantHooks`), and its messages through the runs area.
    pub fn register(&self, server: &Server, runs: &Arc<RunsArea>) {
        server.automations().host.register(Arc::new(Access {
            assistant: self.assistant.clone(),
            google: self.google.clone(),
        }));
        runs.facts.register_assistant(Arc::new(Launcher {
            assistant: self.assistant.clone(),
            automations: server.automations().clone(),
        }));
        runs.turn_hooks.register(Arc::new(Turns {
            brief: self.brief.clone(),
            events: server.events.clone(),
        }));
        self.assistant
            .set_sender(Arc::new(RunsSender { runs: runs.clone() }));
    }
}

/// The assistant's messages, through the runs area.
struct RunsSender {
    runs: Arc<RunsArea>,
}

fn refused(e: RunsError) -> Fail {
    match e {
        RunsError::Board(f) => f,
        other => match other.to_rpc() {
            Ok(rpc) => Fail::Error(rpc),
            Err(defect) => Fail::Defect(defect),
        },
    }
}

impl Sender for RunsSender {
    fn user<'a>(&'a self, task: &'a str, text: &'a str) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async move { self.runs.user_messages.send(task, text, false).await })
    }

    fn board<'a>(&'a self, task: &'a str, text: &'a str) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async move {
            self.runs
                .runs
                .send(
                    task,
                    Outgoing {
                        source: MessageSource::Board,
                        ..Outgoing::user(text)
                    },
                )
                .await
                .map_err(refused)
        })
    }
}
