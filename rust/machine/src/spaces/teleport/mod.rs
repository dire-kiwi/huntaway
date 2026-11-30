//! Teleport (apps/server/src/spaces/Teleport.ts and teleport/; docs/plan/06-server.md, Teleport): a host browser
//! profile's sign-ins (cookies and local storage) brought into a Space. R7.9. The service is [`Teleport`]; the pure
//! parts are the TypeScript's files one for one: [`browsers`], [`crypto`] (chromiumCrypto.ts), [`storage`]
//! (chromiumStorage.ts), [`leveldb`], [`snappy`], [`sites`], [`bundle`], [`wire`] and [`request`] (what
//! `space_request_sign_ins` asks the user).

pub mod browsers;
pub mod bundle;
pub mod crypto;
pub mod leveldb;
pub mod request;
pub mod service;
pub mod sites;
pub mod snappy;
pub mod storage;
pub mod wire;

pub use request::{
    AskInput, Candidate, CheckedSites, Offered, REQUEST_TOOL, approved_sites, ask_input,
    check_sites, pick_profile,
};
pub use service::{CLOSE_BROWSER, Fail, Keyring, SecretTool, Teleport};
