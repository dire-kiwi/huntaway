//! The RPC server (effect 4.1.4's `RpcServer.make` and `makeNoSerialization`, as the TS server runs them on
//! `/api/rpc`): a client's messages in, its requests run, their exits and stream chunks out.
//!
//! # The shape of an RPC group
//!
//! A group is one file here, named for its file in apps/server/src/rpc (`tasks.rs` for `tasks.ts`), with one function,
//! `register`, that adds its methods to the [`Registry`]; [`registry`] below calls each group's `register`, one line
//! per group. Adding a group is adding its file, its `mod` line and its `register` line: nothing else here changes.
//!
//! ```ignore
//! use huntaway_protocol::rpc::profiles as p;
//!
//! pub fn register(r: &mut Registry) {
//!     r.method::<p::ProfilesList, _, _>(|call, ()| async move { answer(call.server.board.profiles_list()) });
//!     r.method::<p::ProfilesUpdate, _, _>(|call, payload| async move {
//!         answer(Profiles::of(&call.server).update(&payload.id, &payload.patch))
//!     });
//! }
//! ```
//!
//! A method is its tag, the scope it needs (None for `public.*`) and its handler. [`Registry::method`] takes a method
//! of the generated contract (`huntaway_protocol::rpc::<group>::<Method>`): its tag, scope and payload type are the
//! contract's, so a handler can't name them wrong, and a method without a payload takes `()` (`null` or absent).
//! ([`Registry::void`] and [`Registry::unary`] name the tag and scope by hand, as the first groups did.) A handler gets
//! a [`Call`] (the server, the request's headers, the session that was let in) and gives a [`Reply`]: an exit
//! ([`answer`], [`success`], [`fail`], [`die`]), or a stream of chunks ([`Reply::Stream`]: the handler spawns what feeds
//! it, and the stream ends with a successful exit when that drops its sender; it stops when the client interrupts or
//! goes, which closes the receiver). Over a websocket, the chunks ready when the last was acknowledged go as one, as a
//! queue's do on Effect's server.
//!
//! A request goes as Effect's server takes it: a method the contract doesn't have is a `Die` ("Unknown request tag:
//! …"), then the payload is decoded (a `Die` with why, if it doesn't), then the `Auth` middleware runs
//! (`Unauthorized`, `Forbidden`), then the handler. A method the contract has but this server doesn't serve yet goes
//! the same way and then fails with `Unavailable { what: "<method> on the Rust host" }` ([`catalog`]): what the TS
//! server answers for a feature this host can't give (`Unavailable` is "something this host cannot do now", which the
//! web client shows as "<What>: <reason>"), and what `scripts/wire-diff.mjs` counts as missing.
//!
//! Over a websocket a stream waits for the client's `Ack` of each chunk before it sends the next; over HTTP it doesn't.

pub mod admin;
pub mod agent_tools;
pub mod analytics;
pub mod approval_rules;
pub mod asana;
pub mod assistant;
pub mod attachments;
pub mod automations;
pub mod board;
pub mod browser;
pub mod catalog;
pub mod checkpoints;
pub mod config_archives;
pub mod desktop;
pub mod devices;
pub mod fanout;
pub mod git;
pub mod github_repos;
pub mod host;
pub mod hub;
pub mod images;
pub mod learning;
pub mod learning_guide;
pub mod link;
pub mod pens;
pub mod permissions;
pub mod plugins;
pub mod profiles;
pub mod projects;
pub mod public;
pub mod push;
pub mod readonly;
pub mod settings_sync;
pub mod spaces;
pub mod speech;
pub mod task_documents;
pub mod tasks;
pub mod telemetry;
pub mod teleport;
pub mod terminal;
pub mod threads;
pub mod tools;
pub mod workflows;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::FutureExt;
use huntaway_platform::changes::{Change, Changes};
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_protocol::envelope::{
    Cause, Exit, FromClient, FromServer, Request, RequestId, header,
};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::ndjson::NdjsonError;
use huntaway_protocol::session::{Scope, Session, bearer};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{Notify, mpsc, oneshot};

use crate::about::About;
use crate::board::{Board, Fail};

/// The groups' methods, in the order `huntaway-rs methods` lists them. One line per group.
pub fn registry() -> Registry {
    let mut r = Registry::default();
    public::register(&mut r);
    host::register(&mut r);
    board::register(&mut r);
    tasks::register(&mut r);
    profiles::register(&mut r);
    projects::register(&mut r);
    pens::register(&mut r);
    attachments::register(&mut r);
    plugins::register(&mut r);
    hub::register(&mut r);
    link::register(&mut r);
    tools::register(&mut r);
    admin::register(&mut r);
    speech::register(&mut r);
    git::register(&mut r);
    github_repos::register(&mut r);
    checkpoints::register(&mut r);
    threads::register(&mut r);
    terminal::register(&mut r);
    permissions::register(&mut r);
    approval_rules::register(&mut r);
    analytics::register(&mut r);
    browser::register(&mut r);
    desktop::register(&mut r);
    devices::register(&mut r);
    spaces::register(&mut r);
    teleport::register(&mut r);
    automations::register(&mut r);
    assistant::register(&mut r);
    images::register(&mut r);
    learning::register(&mut r);
    learning_guide::register(&mut r);
    agent_tools::register(&mut r);
    task_documents::register(&mut r);
    workflows::register(&mut r);
    asana::register(&mut r);
    config_archives::register(&mut r);
    fanout::register(&mut r);
    push::register(&mut r);
    telemetry::register(&mut r);
    settings_sync::register(&mut r);
    r
}

/// What a server needs to answer: its configuration, identity, database, board and bus.
pub struct Server {
    pub config: ServerConfig,
    pub identity: Identity,
    pub about: About,
    pub db: Arc<Db>,
    pub board: Board,
    pub events: Arc<Events>,
    /// What a service tells the reactor after its commit (`lifecycle::Reactor` takes them).
    pub changes: Arc<Changes<Change>>,
    /// The board's writes (`huntaway-board`).
    pub areas: Arc<huntaway_board::Areas>,
    /// The git area's services, made on first use (`git()`).
    git: std::sync::OnceLock<Arc<crate::git_area::GitArea>>,
    /// The runs area, once the composition root has built it (`set_runs`); none in tests that serve the board alone.
    runs: std::sync::OnceLock<Arc<crate::runs_area::RunsArea>>,
    /// R7.13: the plugins, once the composition root has started them (`set_plugins`); none until then.
    plugins: std::sync::OnceLock<Arc<huntaway_mcp::plugins::Plugins>>,
    /// The flow area (reviews, summaries, merges, stacks: `huntaway-flow`), once the composition root has built it.
    flow: std::sync::OnceLock<Arc<crate::flow_area::FlowArea>>,
    /// R7.3: the automations, made on first use (`automations()`).
    automations: std::sync::OnceLock<Arc<huntaway_flow::automations::Automations>>,
    /// R7.5: the assistant area, made on first use (`assistant()`).
    assistant: std::sync::OnceLock<Arc<crate::assistant_area::AssistantArea>>,
    /// R8.3: settings sync, made on first use (`settings_sync()`).
    settings_sync: std::sync::OnceLock<Arc<huntaway_hosts::settings_sync::SettingsSync>>,
    /// R8.2: the board's tool calls (the MCP area's dispatcher), once the composition root has built it: what a call
    /// from another host (`tools.call`, `link.upcalls`) runs on.
    tool_calls: std::sync::OnceLock<Arc<huntaway_mcp::calls::ToolCalls>>,
    /// Tasks' threads (`threads.*`, and what writes to them).
    pub threads: Arc<huntaway_threads::threads::Threads>,
    /// R7.1: the tasks' terminals (`huntaway-machine`).
    pub terminals: Arc<huntaway_machine::terminal::Terminals>,
    /// R7.7: the tasks' browsers (`huntaway-machine`): `browser.*`, `/api/browser/<ticket>`, the `browser` tools.
    pub browsers: Arc<huntaway_machine::browser::Browsers>,
    /// R7.8: computer use (`huntaway-machine`): `desktop.*` and the `desktop` tools.
    pub desktop: Arc<huntaway_machine::desktop::Desktop>,
    /// R7.9: Spaces and their site sign-ins (`huntaway-machine`): `spaces.*`, `signIns.*`, `/api/spaces/v/<ticket>/`
    /// and the `spaces` tools.
    pub spaces: Arc<huntaway_machine::spaces::Spaces>,
    pub sign_ins: Arc<huntaway_machine::spaces::sign_ins::SignIns>,
    /// R7.9: teleport (`huntaway-machine`): `teleport.*`, over the Spaces (`teleport::NoSpaces` until they're ported).
    pub teleport: Arc<huntaway_machine::spaces::teleport::Teleport>,
    /// Permission prompts (`permissions.*`, R4.2), the board's questions and the approval rules (`approvalRules.*`,
    /// R4.5). The runs area registers its `RunLink` with `permissions` and `questions`.
    pub permissions: Arc<huntaway_runs::permissions::Permissions>,
    pub questions: Arc<huntaway_runs::permissions::questions::Questions>,
    pub approval_rules: Arc<huntaway_runs::permissions::rules::ApprovalRules>,
    /// R7.6: learning subjects, their guides and the guides' language servers (`huntaway-assistant`).
    pub learning: Arc<huntaway_assistant::learning::Learning>,
    /// HE-148: the images agents generate, the projects' galleries (`images.*`, the `images` server).
    pub images: Arc<huntaway_mcp::images::Images>,
    /// R7.2: skills and MCP servers for agents (`agentTools.*`, `tasks.skills`, a run's tools).
    pub agent_tools: Arc<huntaway_agents::agent_tools::AgentTools>,
    /// R7.2: a task's documents (`tasks.document`).
    pub documents: Arc<huntaway_assistant::docs::TaskDocuments>,
    /// R7.14: Asana (`profiles.update`'s token, `profiles.asanaTasks`), at `config.asana_url`.
    pub asana: Arc<huntaway_board::asana::Asana>,
    /// R7.14: config archives (`configs.exportArchive`, `configs.importArchive`).
    pub archives: Arc<huntaway_board::archives::ConfigArchives>,
    /// R7.11: Web Push to the board's devices (`hub.push.*`); the composition root spawns its watcher.
    pub push: Arc<huntaway_hosts::push::Push>,
    /// HE-91: the phone app's paired devices (`hub.devices.*`, `public.pair`, a device's session).
    pub devices: Arc<crate::devices::Devices>,
    /// R8.1, R8.3: links between hosts, the relay, the hubs this host dials in to, discovery (`hub.hosts.*`,
    /// `link.*`); the composition root starts them once the server listens.
    pub hosts: Arc<crate::hosts_area::HostsArea>,
    /// R7.11: how late the runtime is (`admin.eventLoop`; the composition root runs its ticker), and telemetry to the
    /// user's ClickHouse (`admin.telemetry*`, the areas' rows; its exporter is the composition root's too).
    pub lag: Arc<huntaway_platform::lag::Lag>,
    pub telemetry: Arc<huntaway_platform::telemetry::Telemetry>,
    methods: Registry,
    /// Numbers for the "fibers" an interrupt names, as Effect's are.
    fibers: AtomicI64,
    /// R9.4: the import record of a read-only rehearsal this server serves (`readonly`), None for the board's own.
    pub rehearsal: Option<huntaway_store::datadir::files::ImportRecord>,
    /// R9.1: restarts, updates, releases and the user service (`admin.*`), once the composition root has built them.
    updater: std::sync::OnceLock<Arc<huntaway_update::updater::Updater>>,
}

/// What a request gives: its exit, or a stream of chunks that ends with a successful exit when the sender is dropped.
pub enum Reply {
    Exit(Exit),
    Stream(mpsc::Receiver<Vec<Value>>),
    /// A stream whose end may be a failure: once the chunks' sender is dropped, the exit `end` gives (a successful one if
    /// its sender is dropped too).
    StreamThen(mpsc::Receiver<Vec<Value>>, oneshot::Receiver<Exit>),
}

/// A successful exit with `value`.
pub fn success(value: impl Serialize) -> Reply {
    match serde_json::to_value(value) {
        Ok(v) => Reply::Exit(Exit::Success { value: Some(v) }),
        Err(e) => die(format!("Failed to encode response: {e}")),
    }
}

/// A defect: the request failed in a way its contract doesn't name.
pub fn die(defect: impl Into<String>) -> Reply {
    Reply::Exit(Exit::Failure {
        cause: vec![Cause::Die {
            defect: Value::String(defect.into()),
        }],
    })
}

/// A failure with one of the contract's errors.
pub fn fail(error: RpcError) -> Reply {
    Reply::Exit(Exit::Failure {
        cause: vec![Cause::Fail {
            error: serde_json::to_value(error).expect("an error always encodes"),
        }],
    })
}

/// A board read's result as an exit.
pub fn answer<A: Serialize>(result: Result<A, Fail>) -> Reply {
    match result {
        Ok(a) => success(a),
        Err(Fail::Error(e)) => fail(e),
        Err(Fail::Defect(d)) => die(d),
    }
}

/// A payload as Effect's schema decoding words its refusals, for the common ones.
pub fn decode<A: DeserializeOwned>(payload: &Value) -> Result<A, String> {
    if !payload.is_object() {
        return Err("Expected object".into());
    }
    decode_any(payload)
}

/// A payload of any of the contract's types, refused as Effect's schema decoding words it ([`word`]).
pub fn decode_any<A: DeserializeOwned>(payload: &Value) -> Result<A, String> {
    serde_path_to_error::deserialize::<_, A>(payload.clone()).map_err(|e| {
        let path = effect_path(e.path());
        word_at(e.inner(), payload, &path)
    })
}

/// A serde path as Effect writes where a refusal is: `["task"]["title"]`, `["ids"][0]`.
fn effect_path(path: &serde_path_to_error::Path) -> String {
    use serde_path_to_error::Segment;
    path.iter()
        .map(|s| match s {
            Segment::Seq { index } => format!("[{index}]"),
            Segment::Map { key } | Segment::Enum { variant: key } => {
                format!("[{}]", serde_json::to_string(key).unwrap_or_default())
            }
            Segment::Unknown => String::new(),
        })
        .collect()
}

/// [`word`], with where in the payload the refusal is: a wrong type there as Effect words it (`Expected string`).
fn word_at(e: &serde_json::Error, payload: &Value, path: &str) -> String {
    let text = e.to_string();
    if text.contains("expected unit") || !payload.is_object() {
        return word(e, payload);
    }
    if let Some(key) = text
        .strip_prefix("missing field `")
        .and_then(|r| r.split('`').next())
    {
        return format!("Missing key\n  at {path}[\"{key}\"]");
    }
    let wanted = text.rsplit_once(", expected ").map(|(_, w)| w.trim());
    let expected = match wanted {
        Some("a string") => Some("string"),
        Some("a boolean") => Some("boolean"),
        Some(w) if w.starts_with('i') || w.starts_with('u') || w.starts_with('f') => Some("number"),
        Some("a sequence") => Some("array"),
        Some(w) if w.starts_with("struct ") || w == "a map" => Some("object"),
        _ => None,
    };
    match expected {
        Some(t) if path.is_empty() => format!("Expected {t}"),
        Some(t) => format!("Expected {t}\n  at {path}"),
        None => word(e, payload),
    }
}

/// A payload's refusal as Effect's schema decoding words the common ones: "Expected null" for a method that takes
/// none, "Expected object" for one that takes an object, a missing key by name.
pub fn word(e: &serde_json::Error, payload: &Value) -> String {
    let text = e.to_string();
    if text.contains("expected unit") {
        return "Expected null".into();
    }
    if !payload.is_object() {
        return "Expected object".into();
    }
    match text
        .strip_prefix("missing field `")
        .and_then(|r| r.split('`').next())
    {
        Some(key) => format!("Missing key\n  at [\"{key}\"]"),
        None => text,
    }
}

/// What a handler is given besides its payload.
pub struct Call {
    pub server: Arc<Server>,
    /// The connection's headers (the upgrade's, or the HTTP request's) followed by the request's own.
    pub headers: Vec<(String, String)>,
    /// Who was let in; None for a `public.*` method, which checks none.
    pub session: Option<Session>,
    /// The RPC connection it came on (`Rpc.ServerClient`'s id): a websocket's or an HTTP request's own number.
    pub connection: u64,
}

impl Call {
    /// A header's value, by name in any case.
    pub fn header(&self, name: &str) -> Option<String> {
        header(&self.headers, name).map(|h| h.into_owned())
    }
}

/// A handler's future.
pub type Handling = Pin<Box<dyn Future<Output = Reply> + Send>>;
/// A request whose payload decoded, waiting for its call (after the middleware).
type Prepared = Box<dyn FnOnce(Call) -> Handling + Send>;
/// Decodes a payload, or says why it doesn't.
type Prepare = Box<dyn Fn(&Value) -> Result<Prepared, String> + Send + Sync>;

/// A method this server answers.
pub struct Method {
    pub tag: &'static str,
    /// The scope a session needs; None for `public.*`.
    pub scope: Option<Scope>,
    prepare: Prepare,
}

/// The methods this server answers, by tag.
#[derive(Default)]
pub struct Registry {
    methods: Vec<Method>,
    by_tag: HashMap<&'static str, usize>,
}

impl Registry {
    /// Leaves a method out (tests of what an unserved method answers, now that every method is served).
    #[cfg(test)]
    fn forget(&mut self, tag: &str) {
        self.methods.retain(|m| m.tag != tag);
        self.by_tag = self
            .methods
            .iter()
            .enumerate()
            .map(|(i, m)| (m.tag, i))
            .collect();
    }

    fn add(&mut self, tag: &'static str, scope: Option<Scope>, prepare: Prepare) {
        assert!(!self.by_tag.contains_key(tag), "{tag} is registered twice");
        self.by_tag.insert(tag, self.methods.len());
        self.methods.push(Method {
            tag,
            scope,
            prepare,
        });
    }

    /// A method that takes no payload: `null` or absent (else "Expected null").
    pub fn void<F, Fut>(&mut self, tag: &'static str, scope: Option<Scope>, handler: F)
    where
        F: Fn(Call) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Reply> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.add(
            tag,
            scope,
            Box::new(move |payload| {
                if !payload.is_null() {
                    return Err("Expected null".into());
                }
                let handler = handler.clone();
                Ok(Box::new(move |call| Box::pin(handler(call)) as Handling))
            }),
        );
    }

    /// A method of the contract, `M` (`huntaway_protocol::rpc::host::UpdateSettings`): its tag and scope are the
    /// contract's, and its payload is decoded into `M::Payload` before the middleware runs (`()` for none).
    pub fn method<M, F, Fut>(&mut self, handler: F)
    where
        M: huntaway_protocol::rpc::Method,
        M::Payload: Send + 'static,
        F: Fn(Call, M::Payload) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Reply> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.add(
            M::TAG,
            M::SCOPE,
            Box::new(move |payload| {
                let p: M::Payload = decode_any(payload)?;
                let handler = handler.clone();
                Ok(Box::new(move |call| Box::pin(handler(call, p)) as Handling))
            }),
        );
    }

    /// A method whose payload is an object, decoded into `P` before the middleware runs.
    pub fn unary<P, F, Fut>(&mut self, tag: &'static str, scope: Option<Scope>, handler: F)
    where
        P: DeserializeOwned + Send + 'static,
        F: Fn(Call, P) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Reply> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.add(
            tag,
            scope,
            Box::new(move |payload| {
                let p: P = decode(payload)?;
                let handler = handler.clone();
                Ok(Box::new(move |call| Box::pin(handler(call, p)) as Handling))
            }),
        );
    }

    /// Whether `payload` is what the method `tag` takes, as its handler would decode it (`huntaway rpc`'s check).
    pub fn check(&self, tag: &str, payload: &Value) -> Option<Result<(), String>> {
        self.get(tag).map(|m| (m.prepare)(payload).map(|_| ()))
    }

    pub fn get(&self, tag: &str) -> Option<&Method> {
        self.by_tag.get(tag).map(|&i| &self.methods[i])
    }

    /// The tags, in the order they were registered.
    pub fn tags(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.methods.iter().map(|m| m.tag)
    }
}

/// The names of the methods this server answers.
pub fn method_names() -> Vec<&'static str> {
    registry().tags().collect()
}

impl Server {
    pub fn new(
        config: ServerConfig,
        identity: Identity,
        db: Arc<Db>,
        board: Board,
        events: Arc<Events>,
    ) -> Server {
        Server::new_with(config, identity, db, board, events, None)
    }

    /// A server over `rehearsal`'s folder (R9.4), read-only, or the board's own (None).
    pub fn new_with(
        config: ServerConfig,
        identity: Identity,
        db: Arc<Db>,
        board: Board,
        events: Arc<Events>,
        rehearsal: Option<huntaway_store::datadir::files::ImportRecord>,
    ) -> Server {
        let about = About::of(&config, &identity, rehearsal.as_ref());
        let areas = Arc::new(huntaway_board::Areas::new(
            db.clone(),
            huntaway_store::datadir::DataDir::at(&config.data_dir),
            config.home.clone(),
            config.no_agents,
        ));
        let threads = threads::service(db.clone(), events.clone());
        let terminals = terminals(&config, &db);
        let browsers = browsers(&config, &db);
        let desktop = desktop(&config, &db, &events);
        let spaces = spaces(&config, &identity, &db);
        let sign_ins = Arc::new(huntaway_machine::spaces::sign_ins::SignIns::new(
            db.clone(),
            spaces.clone(),
        ));
        let teleport = Arc::new(huntaway_machine::spaces::teleport::Teleport::new(
            spaces.clone(),
            db.clone(),
            &config.home,
            &config.config_home,
        ));
        let approval_rules = Arc::new(huntaway_runs::permissions::rules::ApprovalRules::new(
            db.clone(),
        ));
        let permissions = Arc::new(huntaway_runs::permissions::Permissions::new(
            db.clone(),
            threads.clone(),
            areas.changes.clone(),
            approval_rules.clone(),
            huntaway_store::datadir::DataDir::at(&config.data_dir),
        ));
        let questions = Arc::new(huntaway_runs::permissions::questions::Questions::new(
            db.clone(),
            threads.clone(),
        ));
        let learning = Arc::new(huntaway_assistant::learning::Learning::new(
            areas.clone(),
            threads.clone(),
            Arc::new(huntaway_assistant::lsp::LanguageServers::new(
                config.agent_env(),
            )),
        ));
        let images = Arc::new(huntaway_mcp::images::Images::new(
            areas.clone(),
            huntaway_mcp::images::model::ImageModel::new(
                huntaway_mcp::images::model::ModelConfig::of(&config),
                db.clone(),
            ),
            huntaway_runs::task_tmp::TaskTmp::new(
                db.clone(),
                &config.tmp_dir,
                config.task_tmp_root.as_deref(),
                &config.data_dir,
            ),
        ));
        let agent_tools = Arc::new(huntaway_agents::agent_tools::AgentTools::new(
            db.clone(),
            config.data_dir.clone(),
            &config.home,
            huntaway_git::git::Git::new(config.agent_env()),
            huntaway_agents::agent_tools::builtin::BuiltinSkills::read(
                config.skills_dir.as_deref(),
                config.release,
            ),
        ));
        let documents = Arc::new(huntaway_assistant::docs::TaskDocuments::new(
            db.clone(),
            threads.clone(),
            config.data_dir.clone(),
        ));
        let asana = Arc::new(huntaway_board::asana::Asana::new(config.asana_url.clone()));
        let home = config.home.to_string_lossy().into_owned();
        let logins = huntaway_board::claude_login::ClaudeLogins::new(
            &config.platform,
            &config.user,
            &home,
            &config.security_bin,
        );
        board.usage.set_logins(logins.clone());
        let archives = Arc::new(huntaway_board::archives::ConfigArchives::new(
            db.clone(),
            &home,
            logins,
        ));
        let push = huntaway_hosts::push::Push::new(db.clone(), &identity.host_id);
        let devices = Arc::new(crate::devices::Devices::new(
            db.clone(),
            &identity.host_id,
            &identity.host_name,
        ));
        let lag = Arc::new(huntaway_platform::lag::Lag::new(config.lag_log_ms));
        let telemetry = huntaway_platform::telemetry::Telemetry::new(
            db.clone(),
            huntaway_platform::telemetry::Host::of(&config, &identity),
            Some(lag.clone()),
        );
        db.set_telemetry(telemetry.clone());
        let hosts = crate::hosts_area::HostsArea::new(
            &config,
            &identity,
            about.clone(),
            db.clone(),
            events.clone(),
        );
        Server {
            asana,
            archives,
            hosts,
            push,
            devices,
            lag,
            telemetry,
            learning,
            images,
            agent_tools,
            documents,
            permissions,
            questions,
            approval_rules,
            changes: areas.changes.clone(),
            areas,
            terminals,
            browsers,
            desktop,
            spaces,
            sign_ins,
            teleport,
            config,
            identity,
            about,
            db,
            board,
            threads,
            events,
            git: std::sync::OnceLock::new(),
            runs: std::sync::OnceLock::new(),
            plugins: std::sync::OnceLock::new(),
            flow: std::sync::OnceLock::new(),
            automations: std::sync::OnceLock::new(),
            assistant: std::sync::OnceLock::new(),
            settings_sync: std::sync::OnceLock::new(),
            tool_calls: std::sync::OnceLock::new(),
            methods: registry(),
            fibers: AtomicI64::new(1),
            rehearsal,
            updater: std::sync::OnceLock::new(),
        }
    }

    /// The updater (R9.1), if the composition root built one.
    pub fn updater(&self) -> Option<&Arc<huntaway_update::updater::Updater>> {
        self.updater.get()
    }

    /// Gives the server its updater (once).
    pub fn set_updater(&self, updater: Arc<huntaway_update::updater::Updater>) {
        let _ = self.updater.set(updater);
    }

    /// The git area (`huntaway-git`'s services and the board they write through).
    /// Made here, on every server however it was built: its worktrees end their task's terminals before they go
    /// (`Terminals.registered`, 6.1), and stop what the task left running.
    pub fn git(&self) -> &Arc<crate::git_area::GitArea> {
        self.git.get_or_init(|| {
            let git = Arc::new(crate::git_area::GitArea::new(
                &self.config,
                self.db.clone(),
                self.threads.clone(),
                self.areas.clone(),
            ));
            self.terminals.register_teardown(&git.worktrees);
            git
        })
    }

    /// Settings sync (R8.3): this host's side, over the server's fields (`crate::settings_sync`).
    pub fn settings_sync(&self) -> &Arc<huntaway_hosts::settings_sync::SettingsSync> {
        self.settings_sync
            .get_or_init(|| Arc::new(crate::settings_sync::settings_sync(self)))
    }

    /// The automations (R7.3): on the system's clock, in the host's time zone.
    pub fn automations(&self) -> &Arc<huntaway_flow::automations::Automations> {
        self.automations.get_or_init(|| {
            huntaway_flow::automations::Automations::new(huntaway_flow::automations::Parts {
                db: self.db.clone(),
                areas: self.areas.clone(),
                clock: Arc::new(huntaway_flow::automations::service::SystemClock),
                zone: huntaway_flow::automations::schedule::host_zone(),
                agent_env: self.config.agent_env(),
                home: self.config.home.clone(),
                host_id: self.identity.host_id.clone(),
                host_name: self.identity.host_name.clone(),
                permissions: Some(self.permissions.clone()),
                threads: self.threads.clone(),
            })
        })
    }

    /// The assistant area (R7.5): each profile's assistant, its memory, brief, Google and connection cards.
    pub fn assistant(&self) -> &Arc<crate::assistant_area::AssistantArea> {
        self.assistant
            .get_or_init(|| Arc::new(crate::assistant_area::AssistantArea::new(self)))
    }

    /// The runs area, if the composition root built one.
    pub fn runs(&self) -> Option<&Arc<crate::runs_area::RunsArea>> {
        self.runs.get()
    }

    /// Gives the server its runs area (once).
    pub fn set_runs(&self, runs: Arc<crate::runs_area::RunsArea>) {
        let _ = self.runs.set(runs);
    }

    /// R7.13: the plugins this host runs (none before the composition root starts them, and in tests that don't).
    pub fn plugins(&self) -> Arc<huntaway_mcp::plugins::Plugins> {
        self.plugins
            .get()
            .cloned()
            .unwrap_or_else(huntaway_mcp::plugins::Plugins::none)
    }

    /// Gives the server its plugins (once).
    pub fn set_plugins(&self, plugins: Arc<huntaway_mcp::plugins::Plugins>) {
        let _ = self.plugins.set(plugins);
    }

    /// The board's tool calls, if the composition root built them (R8.2).
    pub fn tool_calls(&self) -> Option<&Arc<huntaway_mcp::calls::ToolCalls>> {
        self.tool_calls.get()
    }

    /// Gives the server the board's tool calls (once).
    pub fn set_tool_calls(&self, calls: Arc<huntaway_mcp::calls::ToolCalls>) {
        let _ = self.tool_calls.set(calls);
    }

    /// The flow area, if the composition root built one.
    pub fn flow(&self) -> Option<&Arc<crate::flow_area::FlowArea>> {
        self.flow.get()
    }

    /// Gives the server its flow area (once).
    pub fn set_flow(&self, flow: Arc<crate::flow_area::FlowArea>) {
        let _ = self.flow.set(flow);
    }

    fn next_fiber(&self) -> i64 {
        self.fibers.fetch_add(1, Ordering::Relaxed)
    }

    /// The `Auth` middleware (apps/server/src/rpc/AuthLive.ts): a socket a hub relays carries its session sealed in
    /// its upgrade's headers (`x-huntaway-link`, `x-huntaway-session`), which come before each request's own: such a
    /// request's session is the seal's alone, and its bearer token is ignored; a request header of the same name joins
    /// the upgrade's (`a, b`) and fails the seal. Otherwise the board token gives every scope but `link`, the hub token
    /// `link` alone, and a paired device's token (HE-91) `read` and `operate`: a device's call, a stream's too, ends
    /// with `Unauthorized` once the device is unpaired ([`Server::dispatch_on`]).
    pub(crate) fn authorize(
        &self,
        headers: &[(String, String)],
        scope: Scope,
    ) -> Result<Session, RpcError> {
        if self.rehearsal.is_some() {
            return readonly::authorize(self, headers, scope);
        }
        let link = header(headers, "x-huntaway-link");
        let sealed = header(headers, "x-huntaway-session");
        if link.is_some() || sealed.is_some() {
            let session = huntaway_hosts::seal::open(
                &self.identity.token,
                link.as_deref().unwrap_or(""),
                sealed.as_deref().unwrap_or(""),
                huntaway_hosts::seal::now_ms(),
            )
            .ok_or(RpcError::Unauthorized {})?;
            return if session.has(scope) {
                Ok(session)
            } else {
                Err(RpcError::forbidden(scope.as_str()))
            };
        }
        let authorization = header(headers, "authorization");
        let given = bearer(authorization.as_deref()).ok_or(RpcError::Unauthorized {})?;
        let session = if self.identity.is_board_token(given) {
            Session::board()
        } else if self.identity.is_hub_token(given) {
            Session::hub()
        } else if let Some(device) = self.devices.by_token(given) {
            // HE-91: a paired device, `read` and `operate`.
            Session {
                kind: huntaway_protocol::session::SessionKind::Device,
                scopes: vec![Scope::Read, Scope::Operate],
                device_id: Some(device),
                via_link: None,
            }
        } else {
            return Err(RpcError::Unauthorized {});
        };
        if session.has(scope) {
            Ok(session)
        } else {
            Err(RpcError::forbidden(scope.as_str()))
        }
    }

    /// Runs a request: `headers` are the connection's (the upgrade's, or the HTTP request's) followed by its own.
    pub async fn dispatch(
        self: &Arc<Self>,
        request: &Request,
        headers: Vec<(String, String)>,
    ) -> Reply {
        self.dispatch_on(request, headers, 0).await
    }

    /// [`Server::dispatch`] for a request that came on RPC connection `connection`.
    pub async fn dispatch_on(
        self: &Arc<Self>,
        request: &Request,
        headers: Vec<(String, String)>,
        connection: u64,
    ) -> Reply {
        if self.rehearsal.is_some() {
            return self.dispatch_read_only(request, headers, connection).await;
        }
        let Some(method) = self.methods.get(&request.tag) else {
            return match huntaway_protocol::rpc::find(&request.tag) {
                Some(info) => catalog::unavailable(self, info, &request.payload, &headers),
                None => die(format!("Unknown request tag: {}", request.tag)),
            };
        };
        // The payload is decoded before the middleware runs.
        let prepared = match (method.prepare)(&request.payload) {
            Ok(p) => p,
            Err(why) => return die(why),
        };
        let session = match method.scope {
            None => None,
            Some(scope) => match self.authorize(&headers, scope) {
                Ok(s) => Some(s),
                Err(e) => return fail(e),
            },
        };
        // A paired device's own session ends with its pairing: its call, or its stream, with `Unauthorized`.
        let device = session.as_ref().and_then(|s| {
            (s.kind == huntaway_protocol::session::SessionKind::Device && s.via_link.is_none())
                .then(|| s.device_id.clone())
                .flatten()
        });
        let handling = prepared(Call {
            server: self.clone(),
            headers,
            session,
            connection,
        });
        let Some(device) = device else {
            return handling.await;
        };
        let reply = tokio::select! {
            biased;
            reply = handling => reply,
            _ = self.devices.revoked(&device) => return fail(RpcError::Unauthorized {}),
        };
        device_stream(self.clone(), device, reply)
    }

    /// A request on a read-only rehearsal (R9.4, [`readonly`]): the payload decoded, `AuthReadOnly`, then the route.
    async fn dispatch_read_only(
        self: &Arc<Self>,
        request: &Request,
        headers: Vec<(String, String)>,
        connection: u64,
    ) -> Reply {
        let Some(info) = huntaway_protocol::rpc::find(&request.tag) else {
            return die(format!("Unknown request tag: {}", request.tag));
        };
        let route = readonly::route(info);
        if matches!(route, readonly::Route::Unknown) {
            return die(format!("Unknown request tag: {}", request.tag));
        }
        let method = self.methods.get(&request.tag);
        let prepared = match method.map(|m| (m.prepare)(&request.payload)) {
            Some(Ok(p)) => Some(p),
            Some(Err(why)) => return die(why),
            // A read this server doesn't serve yet: its payload, `Auth`, then `Unavailable`, as on the board.
            None if matches!(route, readonly::Route::Board) => {
                return catalog::unavailable(self, info, &request.payload, &headers);
            }
            // The payload is decoded before `Auth` here too, as Effect's server decodes it.
            None => match catalog::decode_payload(info.tag, &request.payload) {
                Ok(()) => None,
                Err(why) => return die(why),
            },
        };
        let session = match info.scope {
            None => None,
            Some(scope) => match readonly::authorize(self, &headers, scope) {
                Ok(s) => Some(s),
                Err(e) => return fail(e),
            },
        };
        match route {
            readonly::Route::Unknown => die(format!("Unknown request tag: {}", request.tag)),
            readonly::Route::Refused(rpc) => readonly::refused(rpc),
            readonly::Route::Own(answer) => answer(self, &request.payload),
            readonly::Route::Board => match prepared {
                Some(p) => {
                    p(Call {
                        server: self.clone(),
                        headers,
                        session,
                        connection,
                    })
                    .await
                }
                None => die(format!("Unknown request tag: {}", request.tag)),
            },
        }
    }
}

/// A device's stream reply, ended with `Unauthorized` once the device is unpaired; any other reply as it is.
fn device_stream(server: Arc<Server>, device: String, reply: Reply) -> Reply {
    let (mut chunks, end) = match reply {
        Reply::Exit(e) => return Reply::Exit(e),
        Reply::Stream(rx) => (rx, None),
        Reply::StreamThen(rx, end) => (rx, Some(end)),
    };
    let (tx, out) = mpsc::channel(16);
    let (end_tx, end_rx) = oneshot::channel();
    tokio::spawn(async move {
        let revoked = server.devices.revoked(&device);
        tokio::pin!(revoked);
        loop {
            tokio::select! {
                chunk = chunks.recv() => match chunk {
                    Some(c) => if tx.send(c).await.is_err() { return },
                    None => break,
                },
                _ = &mut revoked => {
                    let _ = end_tx.send(Exit::Failure {
                        cause: vec![Cause::Fail {
                            error: serde_json::to_value(RpcError::Unauthorized {}).expect("an error encodes"),
                        }],
                    });
                    return;
                }
                _ = tx.closed() => return,
            }
        }
        if let Some(end) = end
            && let Ok(exit) = end.await
        {
            let _ = end_tx.send(exit);
        }
    });
    Reply::StreamThen(out, end_rx)
}

/// The data folder's terminals, where the tasks' agents work (`StorePlaces` until the runs area has `LaunchFacts`).
pub(crate) fn terminals(
    config: &ServerConfig,
    db: &Arc<Db>,
) -> Arc<huntaway_machine::terminal::Terminals> {
    use huntaway_machine::terminal::{RealCommands, StorePlaces, SystemClock, Terminals, places};
    let data = huntaway_store::datadir::DataDir::at(&config.data_dir);
    let tmp_root = places::tmp_root(
        &config.tmp_dir,
        config.task_tmp_root.as_deref(),
        &config.data_dir,
    );
    let places = StorePlaces::new(db.clone(), data, &config.home, tmp_root);
    Terminals::new(
        db.clone(),
        &config.data_dir,
        config.agent_env(),
        Arc::new(places),
        Arc::new(RealCommands),
        Arc::new(SystemClock::default()),
    )
}

/// The data folder's tasks' browsers: `HUNTAWAY_CHROME`, else Chrome for Testing's build under `<data>/browser/chrome`.
pub(crate) fn browsers(
    config: &ServerConfig,
    db: &Arc<Db>,
) -> Arc<huntaway_machine::browser::Browsers> {
    use huntaway_machine::browser::{Browsers, install::ChromeInstall};
    let install = ChromeInstall::new(
        &config.data_dir,
        config.chrome_bin.clone(),
        config.chrome_release.clone(),
        &config.platform,
    );
    Browsers::new(
        db.clone(),
        &config.data_dir,
        Arc::new(install),
        config.chrome_sandbox,
    )
}

/// The host's computer use: `HUNTAWAY_CUA_DRIVER`, `HUNTAWAY_CUA_DRIVER_RELEASE` and `HUNTAWAY_DESKTOP_LOCKED`.
pub(crate) fn desktop(
    config: &ServerConfig,
    db: &Arc<Db>,
    events: &Arc<Events>,
) -> Arc<huntaway_machine::desktop::Desktop> {
    use huntaway_machine::desktop::{CuaRelease, Desktop, DesktopParts};
    let mut parts = DesktopParts::new(db.clone(), config.data_dir.clone(), events.boot.clone());
    parts.cua_driver = config.cua_driver.clone();
    parts.cua_release = config.cua_release.as_ref().map(|r| CuaRelease {
        version: r.version.clone(),
        url: r.url.clone(),
        bytes: r.bytes.max(0) as u64,
        sha256: r.sha256.clone(),
    });
    parts.desktop_locked = config.desktop_locked;
    parts.path = config.path.clone();
    Desktop::new(parts)
}

/// The host's Spaces: `HUNTAWAY_DOCKER` and `HUNTAWAY_SPACES_IMAGE`, the containers labelled with this host's id.
pub(crate) fn spaces(
    config: &ServerConfig,
    identity: &Identity,
    db: &Arc<Db>,
) -> Arc<huntaway_machine::spaces::Spaces> {
    huntaway_machine::spaces::Spaces::new(huntaway_machine::spaces::SpacesParts {
        db: db.clone(),
        host_id: identity.host_id.clone(),
        base_image: config.spaces_image.clone(),
        docker_bin: config.docker_bin.clone(),
        home: config.home.clone(),
    })
}

/// A request in flight: what stops it, and what its stream waits on for the client's `Ack`.
struct Running {
    abort: tokio::task::AbortHandle,
    ack: Arc<Notify>,
}

/// One client of the RPC server: a websocket, or an HTTP request's body. Its answers go to `out`, in order.
pub struct Client {
    server: Arc<Server>,
    out: mpsc::UnboundedSender<FromServer>,
    /// Streams wait for an `Ack` of each chunk (websocket); not over HTTP.
    acks: bool,
    /// The upgrade's or the HTTP request's headers, which go before each request's own.
    headers: Vec<(String, String)>,
    running: Arc<Mutex<HashMap<RequestId, Running>>>,
    /// Its own number, for what a method keeps per connection (`link.attach`, `link.ticket`).
    connection: u64,
}

/// The numbers of RPC connections.
static CONNECTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Client {
    pub fn new(
        server: Arc<Server>,
        out: mpsc::UnboundedSender<FromServer>,
        acks: bool,
        headers: Vec<(String, String)>,
    ) -> Client {
        Client {
            server,
            out,
            acks,
            headers,
            running: Arc::default(),
            connection: CONNECTIONS.fetch_add(1, Ordering::Relaxed),
        }
    }

    fn send(&self, message: FromServer) {
        let _ = self.out.send(message);
    }

    /// A line the NDJSON parser couldn't read.
    pub fn on_parse_error(&self, error: &NdjsonError) {
        self.send(FromServer::Defect {
            defect: error.defect(),
        });
    }

    /// One message from the client.
    pub fn on_message(&self, value: Value) {
        let message = match FromClient::from_value(value) {
            Ok(m) => m,
            Err(e) => return self.send(FromServer::Defect { defect: e.defect() }),
        };
        match message {
            FromClient::Request(request) => self.start(request),
            FromClient::Ack { request_id } => {
                if let Some(r) = self
                    .running
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&request_id)
                {
                    r.ack.notify_one();
                }
            }
            FromClient::Interrupt { request_id } => {
                let running = self
                    .running
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&request_id);
                if let Some(r) = running {
                    r.abort.abort();
                    self.send(FromServer::interrupted(
                        request_id,
                        self.server.next_fiber(),
                    ));
                }
            }
            FromClient::Ping => self.send(FromServer::Pong),
            // The client sends nothing more: what it asked for still runs (and over HTTP, the answer ends with it).
            FromClient::Eof => {}
        }
    }

    fn start(&self, request: Request) {
        // A notification gets no answer, and this server has none to take.
        if request.is_notification == Some(true) {
            return;
        }
        let id = request.id.clone();
        if self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&id)
        {
            return;
        }
        let headers: Vec<(String, String)> = self
            .headers
            .iter()
            .cloned()
            .chain(request.headers.iter().cloned())
            .collect();
        let server = self.server.clone();
        let connection = self.connection;
        let mut reply: Pin<Box<dyn Future<Output = Reply> + Send>> =
            Box::pin(async move { server.dispatch_on(&request, headers, connection).await });
        // Most methods answer without waiting (a read of the database): they are answered here, in the order they
        // came, as the TS server's single thread answers them.
        let ready = (&mut reply).now_or_never();
        if let Some(Reply::Exit(exit)) = ready {
            return self.send(FromServer::Exit {
                request_id: id,
                exit,
            });
        }
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let ack = Arc::new(Notify::new());
        let (go, wait) = oneshot::channel::<()>();
        let out = self.out.clone();
        let acks = self.acks;
        let table = self.running.clone();
        let ack_wait = ack.clone();
        let request_id = id.clone();
        let task = tokio::spawn(async move {
            // Wait until it is in the table, so that its end always finds it there.
            if wait.await.is_err() {
                return;
            }
            let reply = match ready {
                Some(reply) => reply,
                None => reply.await,
            };
            let id = request_id;
            let mut first = true;
            let (chunks, end) = match reply {
                Reply::Exit(exit) => (None, Ok(exit)),
                Reply::Stream(chunks) => (Some(chunks), Err(None)),
                Reply::StreamThen(chunks, end) => (Some(chunks), Err(Some(end))),
            };
            let exit = match (chunks, end) {
                (None, Ok(exit)) => exit,
                (_, Ok(exit)) => exit,
                (None, Err(_)) => Exit::Success { value: None },
                (Some(mut chunks), Err(end)) => loop {
                    tokio::select! {
                        chunk = chunks.recv() => match chunk {
                            Some(mut values) => {
                                // What else is ready by now goes with it, as Effect's server pulls a stream's next
                                // chunk once the last is acknowledged and a queue gives all it holds. The first
                                // chunk (a snapshot, a replay) is the stream's own.
                                if !first {
                                    while let Ok(more) = chunks.try_recv() {
                                        values.extend(more);
                                    }
                                }
                                first = false;
                                if out.send(FromServer::Chunk { request_id: id.clone(), values }).is_err() {
                                    return;
                                }
                                if acks {
                                    ack_wait.notified().await;
                                }
                            }
                            None => break match end {
                                Some(end) => end.await.unwrap_or(Exit::Success { value: None }),
                                None => Exit::Success { value: None },
                            },
                        },
                        _ = out.closed() => return,
                    }
                },
            };
            // Only if it wasn't interrupted meanwhile.
            if table
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id)
                .is_some()
            {
                let _ = out.send(FromServer::Exit {
                    request_id: id,
                    exit,
                });
            }
        });
        running.insert(
            id,
            Running {
                abort: task.abort_handle(),
                ack,
            },
        );
        let _ = go.send(());
    }

    /// The connection is gone: stop what it asked for.
    pub fn close(&self) {
        for (_, r) in self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
        {
            r.abort.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_protocol::domain::TasksGet;

    #[test]
    fn payload_refusals_read_as_effects() {
        let missing: Result<TasksGet, String> = decode(&serde_json::json!({ "nope": 1 }));
        assert_eq!(missing.unwrap_err(), "Missing key\n  at [\"id\"]");
        let not_object: Result<TasksGet, String> = decode(&Value::Null);
        assert_eq!(not_object.unwrap_err(), "Expected object");
    }

    #[test]
    fn every_method_served_is_the_contracts_with_its_scope() {
        // `registry` panics on a method registered twice.
        let r = registry();
        for tag in r.tags() {
            let info = huntaway_protocol::rpc::find(tag)
                .unwrap_or_else(|| panic!("{tag} isn't a method of the contract"));
            assert_eq!(r.get(tag).unwrap().scope, info.scope, "{tag}");
        }
        assert_eq!(r.get("admin.status").unwrap().scope, Some(Scope::Admin));
        assert_eq!(r.get("public.health").unwrap().scope, None);
    }

    #[test]
    fn the_catalog_lists_every_method_and_whether_it_is_served() {
        let mut r = registry();
        r.forget("workflows.list");
        let listing = catalog::listing(&r);
        assert_eq!(listing.len(), huntaway_protocol::rpc::all().count());
        let served: Vec<&str> = listing
            .iter()
            .filter(|(_, s)| *s)
            .map(|(m, _)| m.tag)
            .collect();
        assert_eq!(served.len(), r.tags().count());
        assert!(listing.iter().any(|(m, s)| m.tag == "workflows.list" && !s));
    }

    fn server() -> Arc<Server> {
        let dir = tempfile::tempdir().unwrap().keep();
        let config = ServerConfig::test(&dir);
        let data = huntaway_platform::DataDir::at(&dir);
        let identity = Identity::load(&data, &config).unwrap();
        let events = Arc::new(Events::new());
        let db = Arc::new(Db::memory(events.clone()));
        let board = Board::new(db.clone(), None);
        Arc::new(Server::new(config, identity, db, board, events))
    }

    fn server_without(tag: &str) -> Arc<Server> {
        let dir = tempfile::tempdir().unwrap().keep();
        let config = ServerConfig::test(&dir);
        let data = huntaway_platform::DataDir::at(&dir);
        let identity = Identity::load(&data, &config).unwrap();
        let events = Arc::new(Events::new());
        let db = Arc::new(Db::memory(events.clone()));
        let board = Board::new(db.clone(), None);
        let mut s = Server::new(config, identity, db, board, events);
        s.methods.forget(tag);
        Arc::new(s)
    }

    fn request(tag: &str, payload: Value) -> Request {
        serde_json::from_value(serde_json::json!({
            "_tag": "Request", "id": "1", "tag": tag, "payload": payload, "headers": []
        }))
        .unwrap()
    }

    fn exit_json(reply: Reply) -> Value {
        match reply {
            Reply::Exit(exit) => serde_json::to_value(exit).unwrap(),
            Reply::Stream(_) | Reply::StreamThen(..) => panic!("a stream"),
        }
    }

    fn types(chunk: &[Value]) -> Vec<&str> {
        chunk.iter().map(|v| v["type"].as_str().unwrap()).collect()
    }

    #[tokio::test]
    async fn board_watch_sends_a_commits_events_together_and_replays_from_a_since() {
        let s = server();
        let board = vec![(
            "authorization".to_owned(),
            format!("Bearer {}", s.identity.token),
        )];
        let watch = |payload: Value| {
            let (s, board) = (s.clone(), board.clone());
            async move { s.dispatch(&request("board.watch", payload), board).await }
        };
        let Reply::Stream(mut live) = watch(serde_json::json!({ "events_only": true })).await
        else {
            panic!("board.watch streams");
        };
        assert_eq!(
            types(&live.recv().await.unwrap()),
            ["hello"],
            "events only: no snapshot"
        );
        let profiles = crate::profiles::Profiles::of(&s);
        let p = profiles
            .create(&serde_json::from_value(serde_json::json!({ "name": "work" })).unwrap())
            .unwrap();
        assert_eq!(types(&live.recv().await.unwrap()), ["profiles_changed"]);
        s.db.tx(|tx| {
            tx.execute_batch(&format!(
                "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
                 VALUES ('pr', '{0}', 'x', 'X', '/x', '/s', '/w', '');
                 INSERT INTO tasks (id, profile_id, title, last_activity_at, created_at, updated_at)
                 VALUES ('t', '{0}', 't', '', '', '');",
                p.id
            ))
        })
        .unwrap();
        profiles.delete(&p.id).unwrap();
        let chunk = live.recv().await.unwrap();
        assert_eq!(
            types(&chunk),
            ["project_deleted", "task_deleted", "profiles_changed"]
        );
        assert_eq!(
            chunk
                .iter()
                .map(|e| e["seq"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            [2, 3, 4]
        );
        // A client that saw up to 2 of this boot gets hello and what came after, not a snapshot.
        let since = serde_json::json!({ "since": { "boot": s.events.boot, "seq": 2 } });
        let Reply::Stream(mut resumed) = watch(since).await else {
            panic!("board.watch streams");
        };
        assert_eq!(
            types(&resumed.recv().await.unwrap()),
            ["hello", "task_deleted", "profiles_changed"]
        );
        // One of another boot gets a snapshot.
        let other = serde_json::json!({ "since": { "boot": "other", "seq": 2 } });
        let Reply::Stream(mut fresh) = watch(other).await else {
            panic!("board.watch streams");
        };
        assert_eq!(types(&fresh.recv().await.unwrap()), ["hello", "snapshot"]);
    }

    #[tokio::test]
    async fn a_method_not_served_is_unavailable_after_its_payload_and_session_are_checked() {
        let s = server_without("workflows.list");
        let board = vec![(
            "authorization".to_owned(),
            format!("Bearer {}", s.identity.token),
        )];
        // workflows.list, left out of this server's registry: a read method of the contract it doesn't serve.
        let reply = s
            .dispatch(
                &request("workflows.list", serde_json::json!({ "project_id": "p" })),
                board.clone(),
            )
            .await;
        assert!(catalog::is_unavailable(&reply, "workflows.list"));
        assert_eq!(
            exit_json(reply)["cause"][0]["error"],
            serde_json::json!({
                "_tag": "Unavailable",
                "what": "workflows.list on the Rust host",
                "reason": catalog::NOT_PORTED,
            })
        );
        // Its payload is decoded first, then its session checked, as for one served.
        let bad = s
            .dispatch(&request("workflows.list", serde_json::json!({})), board)
            .await;
        assert_eq!(
            exit_json(bad)["cause"][0]["defect"],
            "Missing key\n  at [\"project_id\"]"
        );
        let none = s
            .dispatch(
                &request("workflows.list", serde_json::json!({ "project_id": "p" })),
                vec![],
            )
            .await;
        assert_eq!(exit_json(none)["cause"][0]["error"]["_tag"], "Unauthorized");
        // One the contract doesn't have is a defect, as Effect's server answers it.
        let unknown = s
            .dispatch(&request("nope.nothing", Value::Null), vec![])
            .await;
        assert_eq!(
            exit_json(unknown)["cause"][0]["defect"],
            "Unknown request tag: nope.nothing"
        );
    }
}
