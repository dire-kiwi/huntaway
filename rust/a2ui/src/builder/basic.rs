//! The basic catalog's builders (packages/a2ui/src/builder/basic.ts, ported from A2UI's Python agent SDK at 5ff1b05f:
//! builder/v1_0/catalogs/basic.py): its components with the same property order and defaults, and its functions.
//! Like Python's, basic nodes name no catalog: `MacroExpander` stamps the basic catalog's id where needed.
//! Apache-2.0, as the code it ports.
//!
//! Each component is a function of its properties (and envelope fields: `id`, `catalogId`, `accessibility`,
//! `extensions`) as a [`Record`]: `text(record([("text", "Hi")]))`.

use std::sync::Arc;

use super::define::{ComponentFactory, define_component};
use super::models::{ComponentNode, FunctionCall, Record, Value, record};

/// The id of the v1.0 basic catalog the builders below belong to.
pub const BASIC_CATALOG_V1_0_ID: &str =
    "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";

pub const TEXT_VARIANTS: [&str; 2] = ["caption", "body"];
pub const IMAGE_FITS: [&str; 5] = ["contain", "cover", "fill", "none", "scaleDown"];
pub const IMAGE_VARIANTS: [&str; 6] = [
    "icon",
    "avatar",
    "smallFeature",
    "mediumFeature",
    "largeFeature",
    "header",
];
pub const ICON_NAMES: [&str; 59] = [
    "accountCircle",
    "add",
    "arrowBack",
    "arrowForward",
    "attachFile",
    "calendarToday",
    "call",
    "camera",
    "check",
    "close",
    "delete",
    "download",
    "edit",
    "event",
    "error",
    "fastForward",
    "favorite",
    "favoriteOff",
    "folder",
    "help",
    "home",
    "info",
    "locationOn",
    "lock",
    "lockOpen",
    "mail",
    "menu",
    "moreVert",
    "moreHoriz",
    "notificationsOff",
    "notifications",
    "pause",
    "payment",
    "person",
    "phone",
    "photo",
    "play",
    "print",
    "refresh",
    "rewind",
    "search",
    "send",
    "settings",
    "share",
    "shoppingCart",
    "skipNext",
    "skipPrevious",
    "star",
    "starHalf",
    "starOff",
    "stop",
    "upload",
    "visibility",
    "visibilityOff",
    "volumeDown",
    "volumeMute",
    "volumeOff",
    "volumeUp",
    "warning",
];
pub const FLEX_JUSTIFY: [&str; 7] = [
    "start",
    "center",
    "end",
    "spaceBetween",
    "spaceAround",
    "spaceEvenly",
    "stretch",
];
pub const FLEX_ALIGN: [&str; 4] = ["center", "end", "start", "stretch"];
pub const LIST_DIRECTIONS: [&str; 2] = ["vertical", "horizontal"];
pub const LIST_ALIGN: [&str; 4] = ["start", "center", "end", "stretch"];
pub const DIVIDER_AXES: [&str; 2] = ["horizontal", "vertical"];
pub const BUTTON_VARIANTS: [&str; 3] = ["default", "primary", "borderless"];
pub const TEXT_FIELD_VARIANTS: [&str; 4] = ["longText", "number", "shortText", "obscured"];
pub const CHOICE_PICKER_VARIANTS: [&str; 2] = ["multipleSelection", "mutuallyExclusive"];
pub const CHOICE_PICKER_DISPLAY_STYLES: [&str; 2] = ["checkbox", "chips"];

fn factory(
    component: &str,
    fields: &[&str],
    defaults: &[(&str, Value)],
    checks: bool,
) -> ComponentFactory {
    let f = define_component(component, None, fields).defaults(
        defaults
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    );
    if checks {
        f.wire_key("checks", "@checks")
    } else {
        f
    }
}

/// The basic catalog's builder of `component`, or `None` for a name it doesn't have.
pub fn basic_factory(component: &str) -> Option<ComponentFactory> {
    let s = |v: &str| Value::String(v.to_string());
    Some(match component {
        "Text" => factory(
            "Text",
            &["text", "variant", "weight"],
            &[("variant", s("body"))],
            false,
        ),
        "Image" => factory(
            "Image",
            &["url", "description", "fit", "variant", "weight"],
            &[("fit", s("fill")), ("variant", s("mediumFeature"))],
            false,
        ),
        "Icon" => factory("Icon", &["name", "weight"], &[], false),
        "Video" => factory("Video", &["url", "posterUrl", "weight"], &[], false),
        "AudioPlayer" => factory("AudioPlayer", &["url", "description", "weight"], &[], false),
        "Row" => factory(
            "Row",
            &["children", "justify", "align", "weight"],
            &[("justify", s("start")), ("align", s("stretch"))],
            false,
        ),
        "Column" => factory(
            "Column",
            &["children", "justify", "align", "weight"],
            &[("justify", s("start")), ("align", s("stretch"))],
            false,
        ),
        "List" => factory(
            "List",
            &["children", "direction", "align", "weight"],
            &[("direction", s("vertical")), ("align", s("stretch"))],
            false,
        ),
        "Card" => factory("Card", &["child", "weight"], &[], false),
        "Tabs" => factory("Tabs", &["tabs", "weight"], &[], false),
        "Modal" => factory("Modal", &["trigger", "content", "weight"], &[], false),
        "Divider" => factory(
            "Divider",
            &["axis", "weight"],
            &[("axis", s("horizontal"))],
            false,
        ),
        "Button" => factory(
            "Button",
            &["child", "variant", "action", "weight", "checks"],
            &[("variant", s("default"))],
            true,
        ),
        "TextField" => factory(
            "TextField",
            &[
                "label",
                "value",
                "placeholder",
                "variant",
                "weight",
                "checks",
            ],
            &[("variant", s("shortText"))],
            true,
        ),
        "CheckBox" => factory(
            "CheckBox",
            &["label", "value", "weight", "checks"],
            &[],
            true,
        ),
        "ChoicePicker" => factory(
            "ChoicePicker",
            &[
                "label",
                "variant",
                "options",
                "value",
                "displayStyle",
                "filterable",
                "weight",
                "checks",
            ],
            &[
                ("variant", s("mutuallyExclusive")),
                ("displayStyle", s("checkbox")),
                ("filterable", Value::Bool(false)),
            ],
            true,
        ),
        "Slider" => factory(
            "Slider",
            &["label", "min", "max", "value", "steps", "weight", "checks"],
            &[("min", Value::from(0i64))],
            true,
        ),
        "DateTimeInput" => factory(
            "DateTimeInput",
            &[
                "value",
                "enableDate",
                "enableTime",
                "min",
                "max",
                "label",
                "weight",
                "checks",
            ],
            &[
                ("enableDate", Value::Bool(false)),
                ("enableTime", Value::Bool(false)),
            ],
            true,
        ),
        _ => return None,
    })
}

fn make(component: &str, props: Record) -> Arc<ComponentNode> {
    match basic_factory(component) {
        Some(f) => f.make(props),
        None => Arc::new(ComponentNode::new(component, props)),
    }
}

macro_rules! components {
    ($($(#[$doc:meta])* $f:ident => $name:literal),* $(,)?) => {
        $( $(#[$doc])* pub fn $f(props: Record) -> Arc<ComponentNode> { make($name, props) } )*
    };
}

components! {
    text => "Text",
    image => "Image",
    icon => "Icon",
    video => "Video",
    audio_player => "AudioPlayer",
    /// Arranges its children horizontally.
    row => "Row",
    /// Arranges its children vertically.
    column => "Column",
    list => "List",
    card => "Card",
    tabs => "Tabs",
    modal => "Modal",
    divider => "Divider",
    button => "Button",
    text_field => "TextField",
    check_box => "CheckBox",
    /// Selects one or more options from a list.
    choice_picker => "ChoicePicker",
    slider => "Slider",
    date_time_input => "DateTimeInput",
}

/// A `FunctionCall` of the basic catalog's function `name`, its unset (`Null`) optional arguments left out.
pub fn basic_call(name: &str, args: Record, catalog_id: Option<&str>) -> FunctionCall {
    let args: Record = args
        .into_iter()
        .filter(|(_, v)| *v != Value::Null)
        .collect();
    FunctionCall::new(name, Some(args), catalog_id.map(str::to_string))
}

/// Checks that the value is not null, undefined, or empty.
pub fn required(value: impl Into<Value>, catalog_id: Option<&str>) -> FunctionCall {
    basic_call("required", record([("value", value.into())]), catalog_id)
}
/// Checks that the value matches a regular expression string.
pub fn regex(value: impl Into<Value>, pattern: &str, catalog_id: Option<&str>) -> FunctionCall {
    basic_call(
        "regex",
        record([("value", value.into()), ("pattern", Value::from(pattern))]),
        catalog_id,
    )
}
/// Checks string length constraints.
pub fn length(
    value: impl Into<Value>,
    min: Option<f64>,
    max: Option<f64>,
    catalog_id: Option<&str>,
) -> FunctionCall {
    let n = |v: Option<f64>| v.map_or(Value::Null, Value::from);
    basic_call(
        "length",
        record([("value", value.into()), ("min", n(min)), ("max", n(max))]),
        catalog_id,
    )
}
/// Checks numeric range constraints.
pub fn numeric(
    value: impl Into<Value>,
    min: Option<f64>,
    max: Option<f64>,
    catalog_id: Option<&str>,
) -> FunctionCall {
    let n = |v: Option<f64>| v.map_or(Value::Null, Value::from);
    basic_call(
        "numeric",
        record([("value", value.into()), ("min", n(min)), ("max", n(max))]),
        catalog_id,
    )
}
/// Checks that the value is a valid email address.
pub fn email(value: impl Into<Value>, catalog_id: Option<&str>) -> FunctionCall {
    basic_call("email", record([("value", value.into())]), catalog_id)
}
/// Interpolates `${expression}`s (data paths and function calls) into a string.
pub fn format_string(value: impl Into<Value>, catalog_id: Option<&str>) -> FunctionCall {
    basic_call(
        "formatString",
        record([("value", value.into())]),
        catalog_id,
    )
}
/// Opens the URL in a browser or handler (requires user activation).
pub fn open_url(url: impl Into<Value>, catalog_id: Option<&str>) -> FunctionCall {
    basic_call("openUrl", record([("url", url.into())]), catalog_id)
}
/// Logical AND of a list of booleans.
pub fn and(values: Vec<Value>, catalog_id: Option<&str>) -> FunctionCall {
    basic_call(
        "and",
        record([("values", Value::Array(values))]),
        catalog_id,
    )
}
/// Logical OR of a list of booleans.
pub fn or(values: Vec<Value>, catalog_id: Option<&str>) -> FunctionCall {
    basic_call("or", record([("values", Value::Array(values))]), catalog_id)
}
/// Logical NOT of a boolean.
pub fn not(value: impl Into<Value>, catalog_id: Option<&str>) -> FunctionCall {
    basic_call("not", record([("value", value.into())]), catalog_id)
}
