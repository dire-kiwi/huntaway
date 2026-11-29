//! A2UI Express, as `@a2ui/agent` 0.1 reads it: the syntax ([`syntax`]), the compiler that turns a block into A2UI
//! messages ([`compiler`]), and what they know of the board's catalogs ([`facts`]).

pub mod compiler;
pub mod facts;
pub mod processor;
pub mod syntax;
pub mod zod;

pub use compiler::Compiler;
pub use syntax::{Node, Statement, SyntaxError, normalize_source, parse};
