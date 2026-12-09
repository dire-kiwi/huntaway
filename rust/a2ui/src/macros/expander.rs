//! The macro expander (packages/a2ui/src/macros/expander.ts, ported from A2UI's Python agent SDK at 5ff1b05f:
//! transformers/macros/expander.py, `MacroExpander`). A catalog and message transformer: it gives inference formats
//! (Express) catalogs that list the macros, and lowers the macros in the messages a model wrote to the components of
//! the transport catalogs, so a renderer needs only those. Apache-2.0, as the code it ports.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::{Map, Value as Json};

use super::catalogs::{
    CatalogDocs, DEFAULT_MACRO_CATALOG_ID, augment_catalog, component_names_of,
    declares_custom_catalog_id, macro_catalog,
};
use super::definition::{
    Macro, MacroDefinition, MacroVersionFamily, normalize_version_family, to_version_number,
    validate_v1_macro_name,
};
use super::envelope::{
    ENVELOPE_MIXIN_NAMES, EnvelopeKeys, apply_envelope_fields, get_envelope_value, is_envelope_key,
    with_bare_envelope_keys,
};
use super::processor::expand_macro;
use crate::builder::flatten::WireComponent;
use crate::catalog::Catalog;
use crate::error::A2uiError;

const MAX_TRACKED_SURFACES: usize = 256;
const MAX_DEPTH: usize = 16;

/// The level of a message the expander logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        }
    }
}

/// How the expander reports what it skipped or kept.
pub type MacroLog = Arc<dyn Fn(LogLevel, &str) + Send + Sync>;

/// What to do when a macro fails to coerce its arguments or to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnError {
    /// Log a macro that fails and keep its component unexpanded, so its siblings still expand.
    #[default]
    Passthrough,
    /// Fail with an `A2uiValidationError`, for a retry loop that shows the model its mistake.
    Raise,
}

/// How an expander is made.
#[derive(Clone, Default)]
pub struct MacroExpanderOptions {
    /// The base catalog components that stay in the inference catalogs beside the macros; all of them when `None`,
    /// none for an empty list.
    pub passthrough_components: Option<Vec<String>>,
    /// The catalog the macros belong to. Set, a macro expands only where its `@catalogId`, or its surface's default
    /// one, is this id. Also the id of `to_catalog()`.
    pub catalog_id: Option<String>,
    /// Transport catalogs whose component names are registered, to resolve mixed-catalog components.
    pub base_catalogs: Vec<Catalog>,
    /// The protocol version this expander is bound to (`"1.0"`).
    pub protocol_version: Option<String>,
    /// Protocol, catalog and recursion errors are always returned, whatever this is.
    pub on_error: OnError,
    /// How lowered v1.0 components spell their envelope fields: `@catalogId`… (the default) or bare, which the
    /// published `@a2ui/web_core` 0.15 reads. Either is read on input.
    pub envelope_keys: EnvelopeKeys,
    pub log: Option<MacroLog>,
}

/// The default catalog of each surface, by surface id (`None` for a v1.0 surface with none).
pub type SurfaceCatalogs = IndexMap<String, Option<String>>;

/// The surface a list of components is lowered on.
#[derive(Debug, Clone)]
struct SurfaceScope {
    surface_id: Option<String>,
    surface_catalog_id: Option<String>,
    transport_surface_catalog_id: Option<String>,
    surface_known: bool,
    protocol_version: Option<String>,
}

const BODY_KEYS: [&str; 3] = ["surfaceUpdate", "createSurface", "updateComponents"];

fn is_v10_version(version: Option<&str>) -> bool {
    version == Some("1.0")
}

/// A v1.0 message whose body `transform_to_transport` lowered (a `createSurface` or an `updateComponents`).
fn is_lowered_message(dict: &Map<String, Json>) -> bool {
    if dict.get("version").and_then(Json::as_str) != Some("1.0") {
        return false;
    }
    let update = dict.get("updateComponents");
    if let Some(create) = dict.get("createSurface") {
        return update.is_none()
            && create.get("surfaceId").is_some_and(Json::is_string)
            && create.is_object();
    }
    update.is_some_and(|u| {
        u.is_object()
            && u.get("surfaceId").is_some_and(Json::is_string)
            && u.get("components").is_some_and(Json::is_array)
    })
}

/// JavaScript's `String(value)` of a component's id, for the logs.
fn js_string(v: Option<&Json>) -> String {
    match v {
        None => "undefined".into(),
        Some(Json::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// Expands macro components into the primitive components of the transport catalogs.
///
/// 1. `transform_catalogs` turns transport catalogs into inference catalogs: in v1.0 it registers them and adds the
///    macros as a standalone catalog beside them (or into the one whose id is `catalog_id`).
/// 2. `transform_to_inference_catalog` adds the macros to one base catalog.
/// 3. `transform_to_transport` lowers the macros in outbound messages to flat primitive components.
///
/// It records the surfaces `createSurface` makes (up to 256), so keep one per session, or pass `surface_catalogs`.
#[derive(Clone)]
pub struct MacroExpander {
    pub macros: Vec<Macro>,
    pub on_error: OnError,
    pub passthrough_components: Option<HashSet<String>>,
    pub catalog_id: Option<String>,
    pub envelope_keys: EnvelopeKeys,
    by_name: HashMap<String, Macro>,
    explicit_protocol_version: Option<String>,
    target_family: Option<MacroVersionFamily>,
    base_components: HashMap<String, HashSet<String>>,
    catalog_docs: CatalogDocs,
    registered_base_catalog_ids: Vec<String>,
    surfaces: SurfaceCatalogs,
    log: Option<MacroLog>,
}

impl fmt::Debug for MacroExpander {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MacroExpander")
            .field(
                "macros",
                &self.macros.iter().map(|m| &m.name).collect::<Vec<_>>(),
            )
            .field("catalog_id", &self.catalog_id)
            .finish()
    }
}

impl MacroExpander {
    /// An expander of `macros`. Fails if they (or `protocol_version`) mix v0.9 and v1.0, a name is invalid, or a base
    /// catalog's version differs.
    pub fn new(
        macros: Vec<Macro>,
        options: MacroExpanderOptions,
    ) -> Result<MacroExpander, A2uiError> {
        let explicit_protocol_version = options
            .protocol_version
            .as_deref()
            .map(|v| to_version_number(v).to_string());
        let mut families: Vec<MacroVersionFamily> = Vec::new();
        for f in macros.iter().map(|m| m.target_version) {
            if !families.contains(&f) {
                families.push(f);
            }
        }
        if let Some(v) = &explicit_protocol_version {
            let f = normalize_version_family(v)?;
            if !families.contains(&f) {
                families.push(f);
            }
        }
        if families.len() > 1 {
            return Err(A2uiError::Protocol(
                "MacroExpander cannot mix A2UI v0.9 and v1.0 macros or protocol versions.".into(),
            ));
        }
        let target_family = families.first().copied();
        if target_family == Some(MacroVersionFamily::V1_0) {
            for m in &macros {
                validate_v1_macro_name(&m.name)?;
            }
        }
        let by_name = macros.iter().map(|m| (m.name.clone(), m.clone())).collect();
        let mut base_components = HashMap::new();
        if let Some(cid) = &options.catalog_id {
            base_components.insert(cid.clone(), HashSet::new());
        }
        let mut expander = MacroExpander {
            macros,
            on_error: options.on_error,
            passthrough_components: options
                .passthrough_components
                .map(|p| p.into_iter().collect()),
            catalog_id: options.catalog_id,
            envelope_keys: options.envelope_keys,
            by_name,
            explicit_protocol_version,
            target_family,
            base_components,
            catalog_docs: HashMap::new(),
            registered_base_catalog_ids: Vec::new(),
            surfaces: IndexMap::new(),
            log: options.log,
        };
        for catalog in &options.base_catalogs {
            expander.register_catalog(catalog)?;
        }
        Ok(expander)
    }

    fn log(&self, level: LogLevel, message: &str) {
        if let Some(log) = &self.log {
            log(level, message);
        }
    }

    fn definitions(&self) -> Vec<&MacroDefinition> {
        self.macros.iter().map(|m| m.as_ref()).collect()
    }

    /// The id of the standalone macro catalog: `catalog_id`, or `https://a2ui.org/catalogs/macros`.
    pub fn macro_catalog_id(&self) -> &str {
        self.catalog_id
            .as_deref()
            .unwrap_or(DEFAULT_MACRO_CATALOG_ID)
    }

    /// Records a transport catalog's component names, without touching the protocol version.
    fn register_base_components(&mut self, catalog: &Catalog) {
        if catalog.id.is_empty() {
            return;
        }
        let doc = catalog.to_json();
        self.base_components
            .insert(catalog.id.clone(), component_names_of(&doc));
        self.catalog_docs.insert(catalog.id.clone(), doc);
        if !self.registered_base_catalog_ids.contains(&catalog.id) {
            self.registered_base_catalog_ids.push(catalog.id.clone());
        }
    }

    /// Registers a base catalog's component names, to scope mixed-catalog components. Fails if its protocol version
    /// differs from the expander's.
    pub fn register_catalog(&mut self, catalog: &Catalog) -> Result<(), A2uiError> {
        let version = catalog.protocol_version.as_str();
        if !version.is_empty() {
            let family = normalize_version_family(version)?;
            if let Some(target) = self.target_family
                && target != family
            {
                return Err(A2uiError::Protocol(format!(
                    "Cannot register v{version} catalog with v{} MacroExpander.",
                    target.as_str()
                )));
            }
            if self.target_family.is_none() {
                if family == MacroVersionFamily::V1_0 {
                    for m in &self.macros {
                        validate_v1_macro_name(&m.name)?;
                    }
                }
                self.target_family = Some(family);
            }
        }
        self.register_base_components(catalog);
        Ok(())
    }

    /// Turns transport catalogs into inference catalogs for the prompt and the parser, and registers them. In v1.0 the
    /// base catalogs are kept (cut to `passthrough_components`) and `to_catalog()` is added beside them, unless one of
    /// them has the expander's `catalog_id`, which then gets the macros; v0.9 takes one catalog and adds the macros to
    /// it.
    pub fn transform_catalogs(&mut self, catalogs: &[Catalog]) -> Result<Vec<Catalog>, A2uiError> {
        for catalog in catalogs {
            self.register_catalog(catalog)?;
        }
        if catalogs.is_empty() {
            return Ok(if self.macros.is_empty() {
                Vec::new()
            } else {
                vec![self.to_catalog()?]
            });
        }
        if self.target_family == Some(MacroVersionFamily::V1_0) {
            let matching = self
                .catalog_id
                .as_ref()
                .is_some_and(|cid| catalogs.iter().any(|c| &c.id == cid));
            let mut out = Vec::new();
            for c in catalogs {
                if matching && Some(&c.id) == self.catalog_id.as_ref() {
                    out.push(self.transform_to_inference_catalog(c)?);
                } else {
                    match &self.passthrough_components {
                        None => out.push(c.clone()),
                        Some(p) => out.push(c.with_components(|n| p.contains(n))),
                    }
                }
            }
            if !matching && !self.macros.is_empty() {
                out.push(self.to_catalog()?);
            }
            return Ok(out);
        }
        match catalogs {
            [only] => Ok(vec![self.transform_to_inference_catalog(only)?]),
            _ => Err(A2uiError::Catalog(
                "A2UI v0.9 supports only a single catalog per surface.".into(),
            )),
        }
    }

    /// An inference catalog: `base` with the macros' schemas added (and its own components cut to
    /// `passthrough_components`). Registers `base`'s component names.
    pub fn transform_to_inference_catalog(&mut self, base: &Catalog) -> Result<Catalog, A2uiError> {
        let version = base.protocol_version.as_str();
        let family = if version.is_empty() {
            None
        } else {
            Some(normalize_version_family(version)?)
        };
        if let (Some(target), Some(family)) = (self.target_family, family)
            && target != family
        {
            return Err(A2uiError::Protocol(format!(
                "Cannot augment v{version} catalog with v{} macros.",
                target.as_str()
            )));
        }
        let is_v10 = family == Some(MacroVersionFamily::V1_0);
        if is_v10 {
            for m in &self.macros {
                validate_v1_macro_name(&m.name)?;
            }
        }
        let augmented = augment_catalog(
            base,
            &self.definitions(),
            self.passthrough_components.as_ref(),
            is_v10,
        )?;
        self.register_base_components(base);
        Ok(augmented)
    }

    /// A standalone catalog of the macros only, of the expander's `macro_catalog_id`. Its version is the expander's
    /// `protocol_version`, else 1.0 when it has macros or v1.0 catalogs, else 0.9.1 (as Python's).
    pub fn to_catalog(&self) -> Result<Catalog, A2uiError> {
        let version = self.explicit_protocol_version.clone().unwrap_or_else(|| {
            if self.target_family == Some(MacroVersionFamily::V1_0) {
                "1.0".into()
            } else {
                "0.9.1".into()
            }
        });
        let is_v10 = normalize_version_family(&version)? == MacroVersionFamily::V1_0;
        if is_v10 {
            for m in &self.macros {
                validate_v1_macro_name(&m.name)?;
            }
        }
        Ok(macro_catalog(
            &self.definitions(),
            self.macro_catalog_id(),
            &version,
            is_v10,
        ))
    }

    /// Whether `cid` is this expander's macro catalog rather than a transport catalog.
    fn is_pure_macro_sidecar_id(&self, cid: Option<&str>) -> bool {
        cid.is_some_and(|c| {
            !c.is_empty()
                && c == self.macro_catalog_id()
                && !self.registered_base_catalog_ids.iter().any(|r| r == c)
        })
    }

    /// The (inference, transport) default catalog ids of a surface whose default is `cid`.
    fn resolve_surface_catalog_pair(
        &self,
        cid: Option<&str>,
        is_v10: bool,
        rewrite_create_surface: bool,
    ) -> Result<(Option<String>, Option<String>), A2uiError> {
        let norm = cid.filter(|c| !c.is_empty()).map(str::to_string);
        if is_v10 && self.is_pure_macro_sidecar_id(norm.as_deref()) {
            let Some(only) = self.registered_base_catalog_ids.first() else {
                if rewrite_create_surface {
                    return Err(A2uiError::Catalog(format!(
                        "Surface default catalogId '{}' is a standalone macro catalog, and no base catalogs are registered on MacroExpander to resolve a transport catalog.",
                        norm.as_deref().unwrap_or("")
                    )));
                }
                return Ok((norm, None));
            };
            let transport = (self.registered_base_catalog_ids.len() == 1).then(|| only.clone());
            return Ok((norm, transport));
        }
        Ok((norm.clone(), norm))
    }

    fn owners_of(&self, name: &str) -> Vec<String> {
        self.registered_base_catalog_ids
            .iter()
            .filter(|cid| {
                self.base_components
                    .get(*cid)
                    .is_some_and(|n| n.contains(name))
            })
            .cloned()
            .collect()
    }

    fn in_any_base_catalog(&self, name: &str) -> bool {
        self.base_components.values().any(|n| n.contains(name))
    }

    /// Stamps the unique owning catalog of each unannotated lowered v1.0 primitive, from the registered base catalogs.
    fn stamp_lowered_primitives(
        &self,
        primitives: &mut [Json],
        scope: &SurfaceScope,
    ) -> Result<(), A2uiError> {
        if !is_v10_version(scope.protocol_version.as_deref())
            || !scope.surface_known
            || self.registered_base_catalog_ids.is_empty()
        {
            return Ok(());
        }
        let transport = scope.transport_surface_catalog_id.as_deref();
        let surface = scope.surface_id.as_deref().unwrap_or("None");
        for prim in primitives.iter_mut() {
            let Json::Object(prim) = prim else { continue };
            let Some(Json::String(name)) = prim.get("component") else {
                continue;
            };
            let name = name.clone();
            // A macro kept unexpanded (passthrough) is left for the renderer to refuse.
            if self.on_error == OnError::Passthrough
                && self.by_name.contains_key(&name)
                && !self.in_any_base_catalog(&name)
            {
                continue;
            }
            let owners = self.owners_of(&name);
            let custom_catalog_id = !owners.is_empty()
                && owners.iter().all(|cid| {
                    self.catalog_docs
                        .get(cid)
                        .is_some_and(|doc| declares_custom_catalog_id(doc, &name))
                });
            let custom = |n: &str| custom_catalog_id && n == "catalogId";
            if get_envelope_value(prim, "catalogId", true, &custom).is_some_and(|v| !v.is_null()) {
                continue;
            }
            let stamp = |prim: &mut WireComponent, where_: &str| -> Result<(), A2uiError> {
                match owners.as_slice() {
                    [owner] => {
                        let key = if self.envelope_keys == EnvelopeKeys::At {
                            "@catalogId"
                        } else {
                            "catalogId"
                        };
                        prim.insert(key.into(), Json::String(owner.clone()));
                        Ok(())
                    }
                    [] => Err(A2uiError::Catalog(format!(
                        "Expanded component '{name}' has no catalogId on {where_} and is not found in any registered base catalog: {}.",
                        serde_json::to_string(&self.registered_base_catalog_ids)
                            .unwrap_or_default()
                    ))),
                    _ => Err(A2uiError::Catalog(format!(
                        "Expanded component '{name}' has no catalogId on {where_} and is defined in multiple base catalogs: {}. Set catalogId explicitly on the builder node.",
                        serde_json::to_string(&owners).unwrap_or_default()
                    ))),
                }
            };
            match transport {
                None => stamp(prim, &format!("defaultless surface '{surface}'"))?,
                Some(t)
                    if self.registered_base_catalog_ids.iter().any(|r| r == t)
                        && !self
                            .base_components
                            .get(t)
                            .is_some_and(|n| n.contains(&name)) =>
                {
                    stamp(prim, &format!("surface '{surface}' (default '{t}')"))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Lowers outbound messages: the macro components of `createSurface`, `updateComponents` (and v0.9's
    /// `surfaceUpdate`) are expanded into flat primitive components. Messages without macros come back as they are.
    ///
    /// `surface_catalogs`, given, is the default catalog of each surface: the messages' `createSurface` and
    /// `deleteSurface` update a copy of it, not the expander's own record of surfaces.
    ///
    /// Fails with a validation error if a message's version is not the expander's, or (with `OnError::Raise`) a macro
    /// fails; a recursion error past 16 levels of nested macros; a catalog error when a lowered component's catalog
    /// cannot be resolved.
    pub fn transform_to_transport(
        &mut self,
        messages: &[Json],
        surface_catalogs: Option<&SurfaceCatalogs>,
    ) -> Result<Vec<Json>, A2uiError> {
        if self.macros.is_empty() && self.target_family.is_none() {
            return Ok(messages.to_vec());
        }
        let mut own = std::mem::take(&mut self.surfaces);
        let mut copy = surface_catalogs.cloned();
        let active = copy.as_mut().unwrap_or(&mut own);
        let result = self.transform_with(messages, active);
        self.surfaces = own;
        result
    }

    fn transform_with(
        &self,
        messages: &[Json],
        active: &mut SurfaceCatalogs,
    ) -> Result<Vec<Json>, A2uiError> {
        let mut result = Vec::new();
        for msg in messages {
            let Json::Object(original) = msg else {
                result.push(msg.clone());
                continue;
            };
            let mut dict = original.clone();
            let protocol_version = dict
                .get("version")
                .and_then(Json::as_str)
                .map(|v| to_version_number(v).to_string());
            let is_v10 = is_v10_version(protocol_version.as_deref());
            if let Some(v) = &protocol_version {
                let family = normalize_version_family(v)?;
                if let Some(target) = self.target_family
                    && target != family
                {
                    return Err(A2uiError::Protocol(format!(
                        "Cannot lower v{v} message envelope with v{} MacroExpander.",
                        target.as_str()
                    )));
                }
            }
            if self.macros.is_empty() {
                result.push(msg.clone());
                continue;
            }
            if let Some(Json::String(gone)) =
                dict.get("deleteSurface").and_then(|d| d.get("surfaceId"))
            {
                active.shift_remove(gone);
            }

            let mut modified = false;
            for body_key in BODY_KEYS {
                let Some(Json::Object(body_value)) = dict.get(body_key) else {
                    continue;
                };
                let mut body = body_value.clone();
                let mut body_modified = false;
                let surface_id = body
                    .get("surfaceId")
                    .and_then(Json::as_str)
                    .map(str::to_string);
                if body_key == "createSurface"
                    && let Some(sid) = &surface_id
                {
                    let cid = body
                        .get("catalogId")
                        .and_then(Json::as_str)
                        .map(str::to_string);
                    let (inference, transport) =
                        self.resolve_surface_catalog_pair(cid.as_deref(), is_v10, true)?;
                    if transport != cid.clone().filter(|c| !c.is_empty()) {
                        match &transport {
                            Some(t) => body.insert("catalogId".into(), Json::String(t.clone())),
                            None => body.shift_remove("catalogId"),
                        };
                        body_modified = true;
                    }
                    active.shift_remove(sid);
                    active.insert(sid.clone(), inference);
                    if active.len() > MAX_TRACKED_SURFACES
                        && let Some((oldest, _)) = active.shift_remove_index(0)
                    {
                        self.log(LogLevel::Warn, &format!("Evicted oldest tracked surface '{oldest}' from MacroExpander (limit={MAX_TRACKED_SURFACES})"));
                    }
                }

                let known = surface_id.as_ref().is_some_and(|s| active.contains_key(s));
                let (surface_catalog_id, transport_surface_catalog_id) = match &surface_id {
                    Some(s) if known => self.resolve_surface_catalog_pair(
                        active.get(s).and_then(|c| c.as_deref()),
                        is_v10,
                        false,
                    )?,
                    _ => (None, None),
                };
                if let Some(Json::Array(comps)) = body.get("components")
                    && !comps.is_empty()
                {
                    let scope = SurfaceScope {
                        surface_id: surface_id.clone(),
                        surface_catalog_id,
                        transport_surface_catalog_id,
                        surface_known: known,
                        protocol_version: protocol_version.clone(),
                    };
                    let expanded = self.expand_component_list(comps, &scope, 0, &[], None)?;
                    body.insert("components".into(), Json::Array(expanded));
                    body_modified = true;
                }
                if body_modified {
                    dict.insert(body_key.into(), Json::Object(body));
                    modified = true;
                }
            }
            if modified {
                // Python validates it again as its message model; here lowering changed only its components and
                // `createSurface.catalogId`, so its shape is what is checked.
                if !is_lowered_message(&dict) {
                    return Err(A2uiError::Validation("A lowered message must be a v1.0 createSurface or updateComponents message.".into()));
                }
                result.push(Json::Object(dict));
            } else {
                result.push(msg.clone());
            }
        }
        Ok(result)
    }

    /// Whether an unannotated nested component inherits the enclosing macro's catalog.
    fn inherits_enclosing_catalog(
        &self,
        name: &str,
        depth: usize,
        enclosing: Option<&str>,
        surface_catalog_id: Option<&str>,
        active: &[String],
    ) -> bool {
        let Some(enclosing) = enclosing else {
            return false;
        };
        if depth == 0 {
            return false;
        }
        if let Some(s) = surface_catalog_id
            && s != enclosing
            && s != self.macro_catalog_id()
            && !self.base_components.contains_key(s)
        {
            return false;
        }
        if self.in_any_base_catalog(name) {
            return false;
        }
        if active.iter().any(|a| a == name) && !self.base_components.values().any(|n| !n.is_empty())
        {
            return false;
        }
        true
    }

    /// The macro a component invokes, with its effective catalog id; `None` when it is left as it is.
    #[allow(clippy::too_many_arguments)]
    fn resolve_macro(
        &self,
        comp: &WireComponent,
        name: &str,
        is_v10: bool,
        scope: &SurfaceScope,
        depth: usize,
        active: &[String],
        enclosing: Option<&str>,
    ) -> Option<(Macro, Option<String>)> {
        let meta = self.by_name.get(name)?;
        let declared = |n: &str| meta.parameters.contains_key(n);
        let raw_cid = get_envelope_value(comp, "catalogId", is_v10, &declared);
        let has_cid = raw_cid.is_some_and(|v| !v.is_null());
        let effective: Option<String> = if has_cid {
            match raw_cid {
                Some(Json::String(s)) if !s.is_empty() => Some(s.clone()),
                other => {
                    let shown = other.map(|v| v.to_string()).unwrap_or_default();
                    self.log(
                        LogLevel::Warn,
                        &format!(
                            "Skipping macro '{name}' on component '{}': invalid catalogId {shown}",
                            js_string(comp.get("id"))
                        ),
                    );
                    return None;
                }
            }
        } else if self.inherits_enclosing_catalog(
            name,
            depth,
            enclosing,
            scope.surface_catalog_id.as_deref(),
            active,
        ) {
            enclosing.map(str::to_string)
        } else {
            scope.surface_catalog_id.clone()
        };

        if depth > 0 && !has_cid && self.in_any_base_catalog(name) {
            return None;
        }

        if active.iter().any(|a| a == name) {
            let is_base_primitive = effective.as_deref() != enclosing
                || effective.as_ref().is_some_and(|e| {
                    self.base_components
                        .get(e)
                        .is_some_and(|n| n.contains(name))
                })
                || (!has_cid && self.in_any_base_catalog(name));
            if is_base_primitive {
                return None;
            }
        }

        if let Some(cid) = &self.catalog_id {
            if effective.as_ref() != Some(cid) {
                if !has_cid && !scope.surface_known && depth == 0 {
                    self.log(
                        LogLevel::Debug,
                        &format!(
                            "Skipping scoped macro '{name}' on component '{}': surface '{}' has no known catalogId (expected '{cid}')",
                            js_string(comp.get("id")),
                            scope.surface_id.as_deref().unwrap_or("None")
                        ),
                    );
                }
                return None;
            }
        } else if !self.base_components.is_empty()
            && let Some(e) = &effective
        {
            if !self.base_components.contains_key(e) && e != self.macro_catalog_id() {
                return None;
            }
            if self
                .base_components
                .get(e)
                .is_some_and(|n| n.contains(name))
                && self
                    .passthrough_components
                    .as_ref()
                    .is_none_or(|p| p.contains(name))
            {
                return None;
            }
        }
        Some((meta.clone(), effective))
    }

    /// The arguments of a macro instance: its keys other than `component`, `id` and the envelope fields.
    fn arguments_of(
        &self,
        comp: &WireComponent,
        meta: &MacroDefinition,
        is_v10: bool,
    ) -> Map<String, Json> {
        let declared = |n: &str| meta.parameters.contains_key(n);
        if !declared("parameters")
            && let Some(Json::Object(nested)) = comp.get("parameters")
        {
            let mut params = nested.clone();
            for key in ENVELOPE_MIXIN_NAMES {
                if declared(key)
                    && let Some(v) = comp.get(key)
                    && !v.is_null()
                    && !params.contains_key(key)
                {
                    params.insert(key.into(), v.clone());
                }
            }
            return params;
        }
        let excluded: &[&str] = if declared("parameters") {
            &["component", "id"]
        } else {
            &["component", "id", "parameters"]
        };
        comp.iter()
            .filter(|(k, _)| {
                !excluded.contains(&k.as_str()) && !is_envelope_key(k, is_v10, &declared)
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Expands the macro components of a flat component list, recursively.
    fn expand_component_list(
        &self,
        components: &[Json],
        scope: &SurfaceScope,
        depth: usize,
        active: &[String],
        enclosing: Option<&str>,
    ) -> Result<Vec<Json>, A2uiError> {
        let recursion = || {
            A2uiError::Recursion(format!(
                "Macro expansion exceeded maximum recursion depth of {MAX_DEPTH}."
            ))
        };
        if depth > MAX_DEPTH {
            return Err(recursion());
        }
        let is_v10 = is_v10_version(scope.protocol_version.as_deref());
        let mut expanded = Vec::new();
        for comp in components {
            let Json::Object(obj) = comp else {
                expanded.push(comp.clone());
                continue;
            };
            let Some(Json::String(name)) = obj.get("component") else {
                expanded.push(comp.clone());
                continue;
            };
            let Some((meta, effective)) =
                self.resolve_macro(obj, name, is_v10, scope, depth, active, enclosing)
            else {
                expanded.push(comp.clone());
                continue;
            };
            let instance_id = obj.get("id").and_then(Json::as_str);
            let attempt = || -> Result<Vec<Json>, A2uiError> {
                let flat = expand_macro(
                    &meta,
                    &self.arguments_of(obj, &meta, is_v10),
                    instance_id,
                    scope.protocol_version.as_deref(),
                    self.target_family,
                )?;
                let at_keys = is_v10 && self.envelope_keys == EnvelopeKeys::At;
                let mut lowered: Vec<WireComponent> = if at_keys || !is_v10 {
                    flat
                } else {
                    flat.iter().map(with_bare_envelope_keys).collect()
                };
                let declared = |n: &str| meta.parameters.contains_key(n);
                apply_envelope_fields(obj, &declared, &mut lowered, instance_id, is_v10, at_keys);
                let lowered: Vec<Json> = lowered.into_iter().map(Json::Object).collect();
                let mut nested_active = active.to_vec();
                nested_active.push(name.clone());
                let enclosing = effective.clone().or_else(|| self.catalog_id.clone());
                self.expand_component_list(
                    &lowered,
                    scope,
                    depth + 1,
                    &nested_active,
                    enclosing.as_deref(),
                )
            };
            let mut sub = match attempt() {
                Ok(sub) => sub,
                Err(A2uiError::Recursion(_)) => return Err(recursion()),
                Err(e @ (A2uiError::Protocol(_) | A2uiError::Catalog(_))) => return Err(e),
                Err(e) if self.on_error == OnError::Raise => {
                    if e.is_validation() {
                        return Err(e);
                    }
                    return Err(A2uiError::Validation(format!(
                        "Failed to expand macro '{name}' (id='{}'): {}",
                        instance_id.unwrap_or("None"),
                        e.message()
                    )));
                }
                Err(e) => {
                    self.log(
                        LogLevel::Error,
                        &format!("Failed to expand macro '{name}': {}", e.message()),
                    );
                    expanded.push(comp.clone());
                    continue;
                }
            };
            // The components a macro lowers to are fresh records of the expander's own, so they are stamped in place.
            if depth == 0 {
                self.stamp_lowered_primitives(&mut sub, scope)?;
            }
            expanded.extend(sub);
        }
        Ok(expanded)
    }
}
