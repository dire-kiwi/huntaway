//! What the Express compiler and the renderer know of the board's catalogs, recorded from the TypeScript by
//! `scripts/catalog-facts.mjs` into `src/fixtures/express_catalogs.json`: `@a2ui/agent`'s schema helper's answers (each
//! component's properties, required ones, enums and slots), the Zod schemas `@a2ui/web_core` validates with (as a
//! graph), and the child reference fields.

use std::collections::HashMap;
use std::sync::LazyLock;

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value as Json;

/// What a property (or an item or entry inside one) takes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    pub admits_path: bool,
    pub accepts_number: bool,
    pub action: bool,
    pub options: bool,
    /// `Child`, `ChildList` or `Action`, from the schema's references.
    #[serde(rename = "type")]
    pub ty: Option<String>,
    pub items: Option<Box<Slot>>,
    pub props: HashMap<String, Option<Slot>>,
    pub any: Option<Box<Slot>>,
}

impl Slot {
    /// `resolveItemSchema`.
    pub fn item(&self) -> Option<&Slot> {
        self.items.as_deref()
    }

    /// `resolvePropertySchema`.
    pub fn prop(&self, name: &str) -> Option<&Slot> {
        match self.props.get(name) {
            Some(s) => s.as_ref(),
            None => self.any.as_deref(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentFacts {
    pub properties: Vec<String>,
    pub required: Vec<String>,
    pub check_rule: Option<String>,
    pub enums: HashMap<String, Vec<Json>>,
    pub slots: HashMap<String, Option<Slot>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FunctionFacts {
    pub properties: Vec<String>,
    pub types: HashMap<String, String>,
}

/// `CatalogSchemaHelper`'s answers for one catalog.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Helper {
    pub common_types_loaded: bool,
    pub call: String,
    pub path: String,
    pub components: IndexMap<String, ComponentFacts>,
    pub functions: IndexMap<String, FunctionFacts>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZodRefs {
    pub components: IndexMap<String, usize>,
    pub functions: IndexMap<String, usize>,
    pub known_keys: HashMap<String, Option<Vec<String>>>,
}

/// A component's child reference fields (`componentRefMap`).
#[derive(Debug, Clone, Deserialize, Default)]
pub struct RefFields {
    pub single: Vec<String>,
    pub list: Vec<String>,
    pub nested: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogFacts {
    pub protocol_version: String,
    pub helper: Helper,
    pub zod: ZodRefs,
    pub refs: HashMap<String, RefFields>,
}

/// A node of a recorded Zod schema.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum ZodNode {
    Object {
        shape: Vec<(String, usize)>,
        #[serde(rename = "unknownKeys")]
        unknown_keys: String,
        catchall: Option<usize>,
    },
    Union {
        options: Vec<usize>,
    },
    String,
    Number {
        int: bool,
    },
    Boolean,
    Any,
    Unknown,
    Never,
    Null,
    Enum {
        values: Vec<String>,
    },
    Literal {
        value: Json,
    },
    Optional {
        inner: usize,
    },
    Nullable {
        inner: usize,
    },
    Default {
        inner: usize,
        value: Json,
    },
    Array {
        item: usize,
        min: Option<usize>,
        max: Option<usize>,
    },
    Record {
        value: usize,
    },
    Intersection {
        left: usize,
        right: usize,
    },
    Refine {
        inner: usize,
        kind: String,
        message: String,
    },
    Lazy {
        inner: usize,
    },
}

/// All the recorded facts.
#[derive(Debug, Clone, Deserialize)]
pub struct Facts {
    pub catalogs: IndexMap<String, CatalogFacts>,
    pub nodes: Vec<ZodNode>,
    pub accessibility: usize,
    pub metadata: usize,
}

/// The facts of the board's catalogs (the basic one and the macros').
pub static FACTS: LazyLock<Facts> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../fixtures/express_catalogs.json"))
        .expect("the recorded catalog facts read")
});

impl Facts {
    pub fn catalog(&self, id: &str) -> Option<&CatalogFacts> {
        self.catalogs.get(id)
    }
}
