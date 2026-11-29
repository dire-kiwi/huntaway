//! A2UI's v1.0 builder (packages/a2ui/src/builder, ported from the Python agent SDK at commit 5ff1b05f): typed nodes
//! for the basic catalog and for any other catalog, and the flattener that writes a tree as a flat component list.
//! The v0.9 builder is not ported. Apache-2.0, as the code it ports.

pub mod basic;
pub mod define;
pub mod flatten;
pub mod models;

pub use define::{CatalogNodes, ComponentFactory, catalog_nodes, define_component};
pub use flatten::{
    ComponentTree, IdAllocator, WireComponent, flatten_component_tree, flatten_node,
};
pub use models::*;
