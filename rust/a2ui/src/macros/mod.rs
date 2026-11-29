//! A2UI macros (packages/a2ui/src/macros, ported from the Python agent SDK at commit 5ff1b05f): [`define_macro`]
//! declares a high-level component, and [`MacroExpander`] lists the macros in the catalogs an inference format
//! prompts with and lowers them to the transport catalogs' components. v1.0 only. Apache-2.0, as the code it ports.

pub mod catalogs;
pub mod coerce;
pub mod definition;
pub mod envelope;
pub mod expander;
pub mod params;
pub mod processor;
pub mod schema;

pub use catalogs::DEFAULT_MACRO_CATALOG_ID;
pub use coerce::coerce_value;
pub use definition::{
    Macro, MacroDefinition, MacroInstance, MacroParameter, MacroSchemaOptions, MacroVersionFamily,
    RenderArgs, define_macro, normalize_version_family, validate_v1_macro_name,
};
pub use envelope::{EnvelopeKeys, with_bare_envelope_keys};
pub use expander::{
    LogLevel, MacroExpander, MacroExpanderOptions, MacroLog, OnError, SurfaceCatalogs,
};
pub use params::{Kind, Param, ParamType, Presence, param};
pub use schema::{DEFAULT_COMMON_REF_PREFIX, type_schema};
