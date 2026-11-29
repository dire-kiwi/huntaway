//! What runs over the areas once they are built (apps/server/src/lifecycle; docs/plan/06-server.md, How an area
//! reaches upward, Startup): the [`reactor`], the one consumer of `Changes`, and [`recovery`], startup step 5.
//!
//! Both are skeletons (R1.5): the order of every step the TS server takes is written out, each step a call into the
//! area that owns it, and the areas this server doesn't have yet are a comment naming the TS call. A task that ports
//! an area fills its steps in here, in the place the comment holds.

pub mod reactor;
pub mod recovery;

pub use reactor::Reactor;
pub use recovery::recover;
