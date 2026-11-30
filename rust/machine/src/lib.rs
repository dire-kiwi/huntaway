//! Huntaway's areas that drive this machine (HE-141; docs/plan/rust/01-crates.md): terminal, desktop, spaces, browser
//! and speech, each a module. Ported so far: [`browser`], [`desktop`], [`spaces`], [`speech`], [`terminal`].

pub mod browser;
pub mod desktop;
pub mod spaces;
pub mod speech;
pub mod terminal;
