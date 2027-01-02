use rmcp::model::ToolAnnotations;
use serde_json::{Map, Value, json};

use crate::destructive;
use crate::spec::{FieldKind, Spec};
pub(super) fn schema_for(spec: &Spec) -> Map<String, Value> {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("object"));
    let mut properties = Map::new();
    let mut required = Vec::new();
    for field in spec.fields {
        let kind = match field.kind {
            FieldKind::Str => "string",
            FieldKind::Num => "number",
            FieldKind::Bool => "boolean",
            FieldKind::StrList => "array",
            FieldKind::Json => "object",
        };
        let mut property = json!({"type": kind, "description": field.desc});
        if matches!(field.kind, FieldKind::StrList) {
            property["items"] = json!({"type": "string"});
        }
        properties.insert(field.name.to_owned(), property);
        if !field.optional && !destructive::is_optional_field(field.name) {
            required.push(field.name);
        }
    }
    schema.insert("properties".to_owned(), Value::Object(properties));
    schema.insert("required".to_owned(), json!(required));
    schema
}

pub(super) fn annotations_for(tool: &str) -> ToolAnnotations {
    let read_only = tool == "inspect_document";
    let destructive = matches!(
        tool,
        "delete_layer"
            | "delete_layers"
            | "flatten"
            | "merge_down"
            | "merge_selected"
            | "rasterize_layer"
            | "apply_basic_adjustment"
            | "apply_crop"
            | "remove_layer_mask"
    ) || destructive::is_destructive(tool);
    let idempotent = (tool.starts_with("set_") || tool.starts_with("clear_"))
        && !matches!(tool, "set_selection" | "clear_selection");
    ToolAnnotations::new()
        .read_only(read_only)
        .destructive(destructive && !read_only)
        .idempotent(idempotent && !read_only)
        .open_world(false)
}

pub(super) fn live_annotations() -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(false)
        .destructive(true)
        .idempotent(false)
        .open_world(false)
}

pub(super) const LIVE_CALL_TOOL: &str = "live_call";
pub(super) const LIVE_CALL_ABOUT: &str =
    "Run one live editor operation through the opt-in handshake";
pub(super) const LIVE_CALL_FIELDS: &[&str] = &["handshake", "method", "params"];
pub(super) const LIVE_METHODS: &[&str] = &[
    "state",
    "set_layer_visibility",
    "set_layer_opacity",
    "rename_layer",
    "set_layer_locked",
    "set_layer_blend_mode",
    "reorder_layer",
    "transform_layer",
    "set_layer_adjustment",
    "clear_layer_adjustment",
    "rasterize_layer",
    "resize_canvas",
    "crop_canvas",
    "apply_crop",
    "viewport_state",
    "set_zoom",
    "fit_to_screen",
    "select_all",
    "clear_selection",
    "set_selection",
    "invert_selection",
    "undo",
    "redo",
    "ui-snapshot",
];

pub(super) fn live_call_schema() -> Map<String, Value> {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("object"));
    let mut properties = Map::new();
    properties.insert(
        "handshake".to_owned(),
        json!({"type": "string", "description": "Path to the editor handshake file"}),
    );
    properties.insert(
        "method".to_owned(),
        json!({"type": "string", "enum": LIVE_METHODS, "description": "Live method to run"}),
    );
    properties.insert(
        "params".to_owned(),
        json!({"type": "object", "description": "Method arguments such as layer_id, document_id from the last state read, expected_version, and session_generation. rotation and angle are radians in live calls; the CLI keeps the same radians contract"}),
    );
    schema.insert("properties".to_owned(), Value::Object(properties));
    schema.insert("required".to_owned(), json!(["handshake", "method"]));
    schema
}
