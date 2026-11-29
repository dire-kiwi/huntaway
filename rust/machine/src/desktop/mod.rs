//! Computer use (apps/server/src/desktop; docs/plan/06-server.md, As built in 6.10): the host's one Cua Driver
//! ([`driver`], over [`process`]), who drives the desktop ([`claims`]), the operation journal and the `desktop.*` RPCs'
//! service ([`service`]), installing the driver ([`install`]), and the `desktop` server's tools ([`tools`]). R7.8.
//! Tests run `fake-cua-driver` (this crate's binary, `packages/testing/bin/fake-cua-driver.ts` ported), never a real one.

pub mod claims;
pub mod cua;
pub mod driver;
pub mod install;
pub mod process;
pub mod service;
pub mod tools;

pub use claims::{Clock, DesktopClaims, LEASE_MS, SystemClock};
pub use cua::CuaRelease;
pub use driver::{CuaDriver, DriverConfig, IDLE};
pub use install::{CuaInstall, InstallError};
pub use process::DriverError;
pub use service::{Desktop, DesktopParts, SETTING};
