use std::fs;
mod destructive;
#[cfg(unix)]
mod unix_policy;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cap_std::fs::Dir;
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, Command};
use photrez_agent::agent::{Agent, Operation, OperationError};
use photrez_storage::file_io::{FileIo, RootFileIo, root_still_names};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListResourcesResult,
    ListToolsResult, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::transport::stdio;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy)]
enum FieldKind {
    Str,
    Num,
    Bool,
    StrList,
    Json,
}

struct Field {
    name: &'static str,
    kind: FieldKind,
    desc: &'static str,
    optional: bool,
}

struct Spec {
    tool: &'static str,
    cli: &'static str,
    about: &'static str,
    fields: &'static [Field],
}

const PATH: Field = Field {
    name: "path",
    kind: FieldKind::Str,
    desc: "Input .ptz inside a read root",
    optional: false,
};
const OUTPUT: Field = Field {
    name: "output_path",
    kind: FieldKind::Str,
    desc: "New output file inside a write root",
    optional: false,
};
const LAYER: Field = Field {
    name: "layer_id",
    kind: FieldKind::Str,
    desc: "Layer id to change",
    optional: false,
};
const IDS: Field = Field {
    name: "layer_ids",
    kind: FieldKind::StrList,
    desc: "Layer ids to change; repeatable",
    optional: false,
};
const NEW_ID: Field = Field {
    name: "new_id",
    kind: FieldKind::Str,
    desc: "Id for the layer created by this operation",
    optional: false,
};
const NEW_IDS: Field = Field {
    name: "new_layer_ids",
    kind: FieldKind::StrList,
    desc: "Id for each duplicated layer, in source order; repeatable",
    optional: false,
};
const TOKEN: Field = Field {
    name: "confirmation_token",
    kind: FieldKind::Str,
    desc: "Single-use token from prepare_destructive",
    optional: false,
};
const SOURCE: Field = Field {
    name: "source",
    kind: FieldKind::Str,
    desc: "Source .ptz inside a read root",
    optional: false,
};
const OPERATION: Field = Field {
    name: "operation",
    kind: FieldKind::Str,
    desc: "Destructive operation to prepare",
    optional: false,
};
const X: Field = Field {
    name: "x",
    kind: FieldKind::Num,
    desc: "Layer x position",
    optional: false,
};
const Y: Field = Field {
    name: "y",
    kind: FieldKind::Num,
    desc: "Layer y position",
    optional: false,
};
const CONTENT: Field = Field {
    name: "content",
    kind: FieldKind::Str,
    desc: "Text content",
    optional: false,
};
const FONT_FAMILY: Field = Field {
    name: "font_family",
    kind: FieldKind::Str,
    desc: "Font family name",
    optional: false,
};
const FONT_SIZE: Field = Field {
    name: "font_size",
    kind: FieldKind::Num,
    desc: "Positive font size",
    optional: false,
};
const COLOR: Field = Field {
    name: "color",
    kind: FieldKind::Str,
    desc: "Text or fill color",
    optional: false,
};
const KIND: Field = Field {
    name: "kind",
    kind: FieldKind::Str,
    desc: "Shape kind from the ten supported kinds",
    optional: false,
};
const IMAGE: Field = Field {
    name: "image",
    kind: FieldKind::Str,
    desc: "Image file inside a read root",
    optional: false,
};
const ENTRY_ID: Field = Field {
    name: "entry_id",
    kind: FieldKind::Str,
    desc: "Quarantine entry to restore",
    optional: false,
};

static SPECS: &[Spec] = &[
    Spec {
        tool: "inspect_document",
        cli: "inspect",
        about: "List a document's layers, dimensions, and visibility",
        fields: &[PATH],
    },
    Spec {
        tool: "save_document",
        cli: "save",
        about: "Write an unchanged document to a new .ptz",
        fields: &[PATH, OUTPUT],
    },
    Spec {
        tool: "set_layer_visibility",
        cli: "set-layer-visibility",
        about: "Set one layer's visibility and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "visible",
                kind: FieldKind::Bool,
                desc: "Requested visibility",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_layer_opacity",
        cli: "set-layer-opacity",
        about: "Set one layer's opacity and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "opacity",
                kind: FieldKind::Num,
                desc: "Opacity from 0 to 1",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "rename_layer",
        cli: "rename-layer",
        about: "Rename one layer and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "name",
                kind: FieldKind::Str,
                desc: "New layer name",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "reorder_layer",
        cli: "reorder-layer",
        about: "Move a layer to a stack index and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "to",
                kind: FieldKind::Num,
                desc: "Target stack index",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_layer_locked",
        cli: "set-layer-locked",
        about: "Set one layer lock kind and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "lock",
                kind: FieldKind::Str,
                desc: "base, transparency, position, or rotation",
                optional: false,
            },
            Field {
                name: "locked",
                kind: FieldKind::Bool,
                desc: "Requested lock state",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_layer_blend_mode",
        cli: "set-layer-blend-mode",
        about: "Set one layer's blend mode and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "mode",
                kind: FieldKind::Str,
                desc: "One of the twelve blend modes",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_background_flag",
        cli: "set-background-flag",
        about: "Mark one layer as the Background and write a new .ptz",
        fields: &[PATH, LAYER, OUTPUT],
    },
    Spec {
        tool: "delete_layer",
        cli: "delete-layer",
        about: "Delete one layer and write a new .ptz",
        fields: &[PATH, LAYER, OUTPUT],
    },
    Spec {
        tool: "add_layer",
        cli: "add-layer",
        about: "Add a transparent raster layer and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "name",
                kind: FieldKind::Str,
                desc: "New layer name",
                optional: false,
            },
            Field {
                name: "width",
                kind: FieldKind::Num,
                desc: "Whole-pixel width",
                optional: false,
            },
            Field {
                name: "height",
                kind: FieldKind::Num,
                desc: "Whole-pixel height",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "transform_layer",
        cli: "transform-layer",
        about: "Set one layer's transform and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "x",
                kind: FieldKind::Num,
                desc: "Origin x",
                optional: false,
            },
            Field {
                name: "y",
                kind: FieldKind::Num,
                desc: "Origin y",
                optional: false,
            },
            Field {
                name: "scale_x",
                kind: FieldKind::Num,
                desc: "Horizontal scale",
                optional: false,
            },
            Field {
                name: "scale_y",
                kind: FieldKind::Num,
                desc: "Vertical scale",
                optional: false,
            },
            Field {
                name: "rotation",
                kind: FieldKind::Num,
                desc: "Rotation in degrees",
                optional: false,
            },
            Field {
                name: "flip_h",
                kind: FieldKind::Bool,
                desc: "Mirror horizontally",
                optional: false,
            },
            Field {
                name: "flip_v",
                kind: FieldKind::Bool,
                desc: "Mirror vertically",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_layer_adjustment",
        cli: "set-layer-adjustment",
        about: "Set a layer's basic adjustment and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "brightness",
                kind: FieldKind::Num,
                desc: "Brightness",
                optional: false,
            },
            Field {
                name: "contrast",
                kind: FieldKind::Num,
                desc: "Contrast",
                optional: false,
            },
            Field {
                name: "saturation",
                kind: FieldKind::Num,
                desc: "Saturation",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "clear_layer_adjustment",
        cli: "clear-layer-adjustment",
        about: "Clear a layer's basic adjustment and write a new .ptz",
        fields: &[PATH, LAYER, OUTPUT],
    },
    Spec {
        tool: "resize_canvas",
        cli: "resize-canvas",
        about: "Resize the canvas and write a new .ptz",
        fields: &[
            PATH,
            Field {
                name: "width",
                kind: FieldKind::Num,
                desc: "New canvas width",
                optional: false,
            },
            Field {
                name: "height",
                kind: FieldKind::Num,
                desc: "New canvas height",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "crop_canvas",
        cli: "crop-canvas",
        about: "Crop the canvas and write a new .ptz",
        fields: &[
            PATH,
            Field {
                name: "x",
                kind: FieldKind::Num,
                desc: "Crop origin x",
                optional: false,
            },
            Field {
                name: "y",
                kind: FieldKind::Num,
                desc: "Crop origin y",
                optional: false,
            },
            Field {
                name: "width",
                kind: FieldKind::Num,
                desc: "Crop width",
                optional: false,
            },
            Field {
                name: "height",
                kind: FieldKind::Num,
                desc: "Crop height",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "select_all",
        cli: "select-all",
        about: "Select the whole canvas and write a new .ptz",
        fields: &[PATH, OUTPUT],
    },
    Spec {
        tool: "clear_selection",
        cli: "clear-selection",
        about: "Clear the selection and write a new .ptz",
        fields: &[PATH, OUTPUT],
    },
    Spec {
        tool: "set_selection",
        cli: "set-selection",
        about: "Set a rectangular selection and write a new .ptz",
        fields: &[
            PATH,
            Field {
                name: "x",
                kind: FieldKind::Num,
                desc: "Selection x",
                optional: false,
            },
            Field {
                name: "y",
                kind: FieldKind::Num,
                desc: "Selection y",
                optional: false,
            },
            Field {
                name: "width",
                kind: FieldKind::Num,
                desc: "Selection width",
                optional: false,
            },
            Field {
                name: "height",
                kind: FieldKind::Num,
                desc: "Selection height",
                optional: false,
            },
            Field {
                name: "angle",
                kind: FieldKind::Num,
                desc: "Selection angle in degrees",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_layers_visibility",
        cli: "set-layers-visibility",
        about: "Set several layers' visibility in one entry",
        fields: &[
            PATH,
            IDS,
            Field {
                name: "visible",
                kind: FieldKind::Bool,
                desc: "Requested visibility",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_layers_opacity",
        cli: "set-layers-opacity",
        about: "Set several layers' opacity in one entry",
        fields: &[
            PATH,
            IDS,
            Field {
                name: "opacity",
                kind: FieldKind::Num,
                desc: "Opacity from 0 to 1",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_layers_locked",
        cli: "set-layers-locked",
        about: "Set several layers' base lock in one entry",
        fields: &[
            PATH,
            IDS,
            Field {
                name: "locked",
                kind: FieldKind::Bool,
                desc: "Requested lock state",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_layers_blend_mode",
        cli: "set-layers-blend-mode",
        about: "Set several layers' blend mode in one entry",
        fields: &[
            PATH,
            IDS,
            Field {
                name: "mode",
                kind: FieldKind::Str,
                desc: "One of the twelve blend modes",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "duplicate_layer",
        cli: "duplicate-layer",
        about: "Duplicate a layer with its pixels and write a new .ptz",
        fields: &[PATH, LAYER, NEW_ID, OUTPUT],
    },
    Spec {
        tool: "merge_down",
        cli: "merge-down",
        about: "Merge a layer into the one below it",
        fields: &[PATH, LAYER, NEW_ID, OUTPUT],
    },
    Spec {
        tool: "merge_selected",
        cli: "merge-selected",
        about: "Merge several layers into one raster",
        fields: &[PATH, IDS, NEW_ID, OUTPUT],
    },
    Spec {
        tool: "flatten",
        cli: "flatten",
        about: "Flatten every layer into one Background",
        fields: &[PATH, NEW_ID, OUTPUT],
    },
    Spec {
        tool: "rasterize_layer",
        cli: "rasterize-layer",
        about: "Rasterize a shape or text layer",
        fields: &[PATH, LAYER, OUTPUT],
    },
    Spec {
        tool: "apply_basic_adjustment",
        cli: "apply-basic-adjustment",
        about: "Bake a layer's basic adjustment into its pixels",
        fields: &[PATH, LAYER, OUTPUT],
    },
    Spec {
        tool: "apply_crop",
        cli: "apply-crop",
        about: "Crop the canvas with optional straighten, target size, and fill",
        fields: &[
            PATH,
            Field {
                name: "x",
                kind: FieldKind::Num,
                desc: "Crop origin x",
                optional: false,
            },
            Field {
                name: "y",
                kind: FieldKind::Num,
                desc: "Crop origin y",
                optional: false,
            },
            Field {
                name: "width",
                kind: FieldKind::Num,
                desc: "Crop width",
                optional: false,
            },
            Field {
                name: "height",
                kind: FieldKind::Num,
                desc: "Crop height",
                optional: false,
            },
            Field {
                name: "rotation",
                kind: FieldKind::Num,
                desc: "Optional straighten angle in degrees",
                optional: true,
            },
            Field {
                name: "target_width",
                kind: FieldKind::Num,
                desc: "Optional output width after rotation",
                optional: true,
            },
            Field {
                name: "target_height",
                kind: FieldKind::Num,
                desc: "Optional output height after rotation",
                optional: true,
            },
            Field {
                name: "delete_cropped_pixels",
                kind: FieldKind::Bool,
                desc: "Optional destructive pixel discard, on by default",
                optional: true,
            },
            Field {
                name: "fill_background",
                kind: FieldKind::Str,
                desc: "Optional background fill colour under the crop",
                optional: true,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "render_document",
        cli: "render",
        about: "Render a document to a new PNG",
        fields: &[PATH, OUTPUT],
    },
    Spec {
        tool: "duplicate_layers",
        cli: "duplicate-layers",
        about: "Duplicate several layers with their pixels in one entry",
        fields: &[PATH, IDS, NEW_IDS, OUTPUT],
    },
    Spec {
        tool: "delete_layers",
        cli: "delete-layers",
        about: "Delete several layers in one entry",
        fields: &[PATH, IDS, OUTPUT],
    },
    Spec {
        tool: "invert_selection",
        cli: "invert-selection",
        about: "Invert the selection and write a new .ptz",
        fields: &[PATH, OUTPUT],
    },
    Spec {
        tool: "prepare_destructive",
        cli: "prepare-destructive",
        about: "Preview a destructive operation and issue a single-use token",
        fields: &[OPERATION, PATH],
    },
    Spec {
        tool: "delete_file",
        cli: "delete-file",
        about: "Move a file into quarantine after confirmation",
        fields: &[PATH, TOKEN],
    },
    Spec {
        tool: "overwrite_file",
        cli: "overwrite-file",
        about: "Replace a file after confirmation, keeping the old one in quarantine",
        fields: &[SOURCE, PATH, TOKEN],
    },
    Spec {
        tool: "restore_quarantine",
        cli: "restore-quarantine",
        about: "Restore a quarantined file to its original path",
        fields: &[ENTRY_ID],
    },
    #[allow(clippy::too_many_arguments)]
    Spec {
        tool: "add_text_layer",
        cli: "add-text-layer",
        about: "Add a text layer to an existing document",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "name",
                kind: FieldKind::Str,
                desc: "Layer name",
                optional: false,
            },
            Field {
                name: "width",
                kind: FieldKind::Num,
                desc: "Layer width in whole pixels",
                optional: false,
            },
            Field {
                name: "height",
                kind: FieldKind::Num,
                desc: "Layer height in whole pixels",
                optional: false,
            },
            X,
            Y,
            CONTENT,
            FONT_FAMILY,
            FONT_SIZE,
            COLOR,
            Field {
                name: "font_weight",
                optional: true,
                kind: FieldKind::Num,
                desc: "Optional font weight",
            },
            Field {
                name: "font_style",
                optional: true,
                kind: FieldKind::Str,
                desc: "Optional normal or italic",
            },
            Field {
                name: "align",
                optional: true,
                kind: FieldKind::Str,
                desc: "Optional left, center, or right",
            },
            Field {
                name: "line_height",
                optional: true,
                kind: FieldKind::Num,
                desc: "Optional line height",
            },
            Field {
                name: "letter_spacing",
                optional: true,
                kind: FieldKind::Num,
                desc: "Optional letter spacing",
            },
            Field {
                name: "box_mode",
                optional: true,
                kind: FieldKind::Str,
                desc: "Optional point or area",
            },
            Field {
                name: "box_width",
                optional: true,
                kind: FieldKind::Num,
                desc: "Optional text box width",
            },
            Field {
                name: "box_height",
                optional: true,
                kind: FieldKind::Num,
                desc: "Optional text box height",
            },
            Field {
                name: "stroke_width",
                optional: true,
                kind: FieldKind::Num,
                desc: "Optional text outline width",
            },
            Field {
                name: "stroke_color",
                optional: true,
                kind: FieldKind::Str,
                desc: "Optional text outline color",
            },
            Field {
                name: "stroke_align",
                optional: true,
                kind: FieldKind::Str,
                desc: "Optional outside, center, or inside outline",
            },
            Field {
                name: "underline",
                optional: true,
                kind: FieldKind::Bool,
                desc: "Optional underline toggle",
            },
            Field {
                name: "strikethrough",
                optional: true,
                kind: FieldKind::Bool,
                desc: "Optional strikethrough toggle",
            },
            Field {
                name: "uppercase",
                optional: true,
                kind: FieldKind::Bool,
                desc: "Optional uppercase toggle",
            },
            OUTPUT,
        ],
    },
    #[allow(clippy::too_many_arguments)]
    Spec {
        tool: "add_shape_layer",
        cli: "add-shape-layer",
        about: "Add a shape layer to an existing document",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "name",
                kind: FieldKind::Str,
                desc: "Layer name",
                optional: false,
            },
            Field {
                name: "width",
                kind: FieldKind::Num,
                desc: "Layer width in whole pixels",
                optional: false,
            },
            Field {
                name: "height",
                kind: FieldKind::Num,
                desc: "Layer height in whole pixels",
                optional: false,
            },
            X,
            Y,
            KIND,
            Field {
                name: "radius",
                optional: true,
                kind: FieldKind::Num,
                desc: "Optional corner radius",
            },
            Field {
                name: "fill_color",
                optional: true,
                kind: FieldKind::Str,
                desc: "Optional solid fill color",
            },
            Field {
                name: "fill_gradient",
                optional: true,
                kind: FieldKind::Json,
                desc: "Optional gradient fill object (kind, start, end, radius, stops)",
            },
            Field {
                name: "stroke_color",
                optional: true,
                kind: FieldKind::Str,
                desc: "Optional stroke color",
            },
            Field {
                name: "stroke_width",
                optional: true,
                kind: FieldKind::Num,
                desc: "Optional stroke width",
            },
            Field {
                name: "stroke_enabled",
                optional: true,
                kind: FieldKind::Bool,
                desc: "Optional stroke toggle",
            },
            Field {
                name: "arrow_head",
                optional: true,
                kind: FieldKind::Bool,
                desc: "Optional arrow head toggle",
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "create_document",
        cli: "create-document",
        about: "Create an empty document with the given dimensions",
        fields: &[
            Field {
                name: "document_id",
                kind: FieldKind::Str,
                desc: "Id for the new document",
                optional: false,
            },
            Field {
                name: "name",
                kind: FieldKind::Str,
                desc: "Name for the new document",
                optional: false,
            },
            Field {
                name: "width",
                kind: FieldKind::Num,
                desc: "Canvas width in whole pixels",
                optional: false,
            },
            Field {
                name: "height",
                kind: FieldKind::Num,
                desc: "Canvas height in whole pixels",
                optional: false,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "add_image_layer",
        cli: "add-image-layer",
        about: "Add a decoded image as a raster layer",
        fields: &[
            PATH,
            IMAGE,
            LAYER,
            Field {
                name: "name",
                kind: FieldKind::Str,
                desc: "Layer name",
                optional: false,
            },
            X,
            Y,
            OUTPUT,
        ],
    },
    Spec {
        tool: "paint_gradient",
        cli: "paint-gradient",
        about: "Paint a gradient as a raster layer",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "name",
                kind: FieldKind::Str,
                desc: "Layer name",
                optional: false,
            },
            X,
            Y,
            Field {
                name: "width",
                kind: FieldKind::Num,
                desc: "Gradient width in whole pixels",
                optional: false,
            },
            Field {
                name: "height",
                kind: FieldKind::Num,
                desc: "Gradient height in whole pixels",
                optional: false,
            },
            Field {
                name: "gradient",
                optional: false,
                kind: FieldKind::Json,
                desc: "Gradient object (kind, start, end, radius, stops)",
            },
            OUTPUT,
        ],
    },
];

fn read_root_arg() -> Arg {
    Arg::new("read-root")
        .long("read-root")
        .value_name("DIR")
        .num_args(1)
        .action(ArgAction::Append)
        .help("Directory an input path may resolve inside; repeatable")
}

fn write_root_arg() -> Arg {
    Arg::new("write-root")
        .long("write-root")
        .value_name("DIR")
        .num_args(1)
        .action(ArgAction::Append)
        .help("Directory an output path may resolve inside; repeatable")
}

fn json_arg() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Write one JSON result to stdout")
}

fn field_arg(field: &Field) -> Arg {
    if field.name == "path" {
        return Arg::new("input")
            .value_name("INPUT.ptz")
            .required(true)
            .help(field.desc);
    }
    if field.name == "output_path" {
        return Arg::new("output")
            .value_name("OUTPUT")
            .required(true)
            .help(field.desc);
    }
    let long = match field.name {
        "layer_id" | "layer_ids" => "layer",
        "new_id" => "new-id",
        "new_layer_ids" => "new-layer-id",
        "confirmation_token" => "confirmation-token",
        "entry_id" => "entry-id",
        "scale_x" => "scale-x",
        "scale_y" => "scale-y",
        other => other,
    };
    let mut arg = Arg::new(field.name)
        .long(long)
        .value_name(long)
        .num_args(1)
        .help(field.desc);
    if matches!(field.kind, FieldKind::StrList) {
        arg = arg.action(ArgAction::Append);
    }
    if field.optional || destructive::is_optional_field(field.name) {
        arg
    } else {
        arg.required(true)
    }
}

fn cli() -> Command {
    let mut app = Command::new("photrez-agent")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Inspect and edit Photrez documents without starting the editor")
        .subcommand_required(true)
        .arg_required_else_help(true);
    for spec in SPECS {
        let mut command = Command::new(spec.cli).about(spec.about);
        if spec.tool != "inspect_document" {
            command = command.arg(write_root_arg());
        }
        command = command.arg(read_root_arg());
        command = command.arg(json_arg());
        for field in spec.fields {
            command = command.arg(field_arg(field));
        }
        if destructive::is_destructive(spec.tool) {
            command = command.arg(
                Arg::new("allow-destructive")
                    .long("allow-destructive")
                    .action(ArgAction::SetTrue)
                    .help("Allow this destructive operation with an explicit confirmation token"),
            );
        }
        app = app.subcommand(command);
    }
    app.subcommand(
        Command::new("mcp")
            .about("Serve the same operations as an MCP stdio server")
            .arg(read_root_arg())
            .arg(write_root_arg())
            .arg(
                Arg::new("allow-destructive")
                    .long("allow-destructive")
                    .action(ArgAction::SetTrue)
                    .help("Expose confirmed destructive operations over MCP"),
            ),
    )
    .subcommand(
        Command::new("live")
            .about("Read and change the document currently open in Photrez")
            .arg(
                Arg::new("handshake")
                    .long("handshake")
                    .value_name("FILE")
                    .num_args(1)
                    .required(true)
                    .help("Bridge handshake file written by the editor"),
            )
            .arg(
                Arg::new("method")
                    .long("method")
                    .value_name("METHOD")
                    .num_args(1)
                    .value_parser([
                        "state",
                        "set-layer-visibility",
                        "undo",
                        "redo",
                        "ui-snapshot",
                        "set-layer-opacity",
                        "rename-layer",
                        "set-layer-locked",
                        "set-layer-blend-mode",
                        "reorder-layer",
                        "transform-layer",
                        "set-layer-adjustment",
                        "clear-layer-adjustment",
                        "rasterize-layer",
                        "resize-canvas",
                        "crop-canvas",
                        "apply-crop",
                        "viewport-state",
                        "set-zoom",
                        "fit-to-screen",
                        "select-all",
                        "clear-selection",
                        "set-selection",
                        "invert-selection",
                    ])
                    .required(true)
                    .help("Live operation to run"),
            )
            .arg(
                Arg::new("layer")
                    .long("layer")
                    .value_name("ID")
                    .num_args(1)
                    .help("Layer id for set-layer-visibility"),
            )
            .arg(
                Arg::new("visible")
                    .long("visible")
                    .value_name("BOOL")
                    .num_args(1)
                    .value_parser(["true", "false"])
                    .help("Requested visibility"),
            )
            .arg(
                Arg::new("expected-version")
                    .long("expected-version")
                    .value_name("N")
                    .num_args(1)
                    .help("Version observed in the last state read"),
            )
            .arg(
                Arg::new("document-id")
                    .long("document-id")
                    .value_name("ID")
                    .num_args(1)
                    .help("Document id observed in the last state read; required for writes"),
            )
            .arg(
                Arg::new("session-generation")
                    .long("session-generation")
                    .value_name("N")
                    .num_args(1)
                    .help(
                        "Session generation observed in the last state read; required for writes",
                    ),
            )
            .arg(
                Arg::new("opacity")
                    .long("opacity")
                    .value_name("N")
                    .num_args(1)
                    .help("Requested opacity from 0 to 1"),
            )
            .arg(
                Arg::new("name")
                    .long("name")
                    .value_name("TEXT")
                    .num_args(1)
                    .help("Requested layer name"),
            )
            .arg(
                Arg::new("locked")
                    .long("locked")
                    .value_name("BOOL")
                    .num_args(1)
                    .value_parser(["true", "false"])
                    .help("Requested base lock state"),
            )
            .arg(
                Arg::new("mode")
                    .long("mode")
                    .value_name("MODE")
                    .num_args(1)
                    .help("Requested blend mode"),
            )
            .arg(
                Arg::new("to")
                    .long("to")
                    .value_name("N")
                    .num_args(1)
                    .help("Requested stack index"),
            )
            .arg(
                Arg::new("x")
                    .long("x")
                    .value_name("N")
                    .num_args(1)
                    .help("Selection x"),
            )
            .arg(
                Arg::new("y")
                    .long("y")
                    .value_name("N")
                    .num_args(1)
                    .help("Selection y"),
            )
            .arg(
                Arg::new("width")
                    .long("width")
                    .value_name("N")
                    .num_args(1)
                    .help("Selection width"),
            )
            .arg(
                Arg::new("height")
                    .long("height")
                    .value_name("N")
                    .num_args(1)
                    .help("Selection height"),
            )
            .arg(
                Arg::new("angle")
                    .long("angle")
                    .value_name("N")
                    .num_args(1)
                    .help("Selection angle in degrees"),
            )
            .arg(
                Arg::new("rotation")
                    .long("rotation")
                    .value_name("N")
                    .num_args(1)
                    .help("Layer rotation in degrees for transform-layer"),
            )
            .arg(
                Arg::new("scale-x")
                    .long("scale-x")
                    .value_name("N")
                    .num_args(1)
                    .help("Transform scale x"),
            )
            .arg(
                Arg::new("scale-y")
                    .long("scale-y")
                    .value_name("N")
                    .num_args(1)
                    .help("Transform scale y"),
            )
            .arg(
                Arg::new("flip-h")
                    .long("flip-h")
                    .value_name("BOOL")
                    .num_args(1)
                    .value_parser(["true", "false"])
                    .help("Horizontal flip"),
            )
            .arg(
                Arg::new("flip-v")
                    .long("flip-v")
                    .value_name("BOOL")
                    .num_args(1)
                    .value_parser(["true", "false"])
                    .help("Vertical flip"),
            )
            .arg(
                Arg::new("brightness")
                    .long("brightness")
                    .value_name("N")
                    .num_args(1)
                    .help("Adjustment brightness"),
            )
            .arg(
                Arg::new("contrast")
                    .long("contrast")
                    .value_name("N")
                    .num_args(1)
                    .help("Adjustment contrast"),
            )
            .arg(
                Arg::new("saturation")
                    .long("saturation")
                    .value_name("N")
                    .num_args(1)
                    .help("Adjustment saturation"),
            )
            .arg(
                Arg::new("zoom")
                    .long("zoom")
                    .value_name("N")
                    .num_args(1)
                    .help("Requested viewport zoom"),
            )
            .arg(
                Arg::new("delete-cropped-pixels")
                    .long("delete-cropped-pixels")
                    .value_name("BOOL")
                    .num_args(1)
                    .value_parser(["true", "false"])
                    .help("Discard pixels outside the crop; on by default when omitted"),
            )
            .after_help(
                "set-zoom and fit-to-screen write the live viewport, so read state first and \
                 pass --document-id, --session-generation, and --expected-version with them. \
                 viewport-state is read-only and takes no binding flags.",
            ),
    )
}

fn fields_from_matches(spec: &Spec, matches: &ArgMatches) -> Map<String, Value> {
    let mut fields = Map::new();
    for field in spec.fields {
        let value = if field.name == "path" {
            matches
                .get_one::<String>("input")
                .cloned()
                .map(Value::String)
        } else if field.name == "output_path" {
            matches
                .get_one::<String>("output")
                .cloned()
                .map(Value::String)
        } else if matches!(field.kind, FieldKind::StrList) {
            matches
                .get_many::<String>(field.name)
                .map(|values| json!(values.collect::<Vec<_>>()))
        } else if matches!(field.kind, FieldKind::Json) {
            // Keep the raw string; f_opt_json reports a malformed payload as
            // invalid input instead of treating it as an omitted field.
            matches
                .get_one::<String>(field.name)
                .map(|text| Value::String(text.clone()))
        } else {
            matches
                .get_one::<String>(field.name)
                .cloned()
                .map(Value::String)
        };
        if let Some(value) = value {
            fields.insert(field.name.to_owned(), value);
        }
    }
    fields
}

fn f_str(fields: &Map<String, Value>, key: &str) -> Result<String, String> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("missing or invalid field {key}"))
}

fn f_num(fields: &Map<String, Value>, key: &str) -> Result<f64, String> {
    if let Some(value) = fields.get(key).and_then(Value::as_f64) {
        return Ok(value);
    }
    fields
        .get(key)
        .and_then(Value::as_str)
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| format!("missing or invalid number {key}"))
}

// Red: CLI numbers arrived as strings and were dropped, so apply-crop used the
// crop rectangle size. An explicit null also defaulted, hiding a bad payload.
// Green: only an absent key defaults; finite numbers and finite numeric strings
// parse, and null or other malformed values are input errors.
fn f_opt_num(fields: &Map<String, Value>, key: &str) -> Result<Option<f64>, String> {
    match fields.get(key) {
        None => Ok(None),
        Some(value) => {
            let number = value
                .as_f64()
                .or_else(|| value.as_str().and_then(|text| text.parse::<f64>().ok()))
                .filter(|number| number.is_finite())
                .ok_or_else(|| format!("invalid number for field {key}"))?;
            Ok(Some(number))
        }
    }
}

// Only an absent key defaults. A supplied non-string value is a bad payload and
// must not silently fall back to the operation default.
fn f_opt_str(fields: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match fields.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_owned()))
            .ok_or_else(|| format!("field {key} must be a string")),
    }
}

// Red: a misspelled boolean value parsed as absent, so the agent applied the
// destructive default. An explicit null did the same, although null is not an
// omission in the live parser or the boolean schema. Green: only absence
// defaults; null and other malformed values are rejected and explicit `false`
// stays non-destructive.
fn f_opt_bool(fields: &Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match fields.get(key) {
        None => Ok(None),
        Some(Value::Null) => Err(format!("invalid boolean for field {key}")),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(Value::String(text)) => match text.as_str() {
            "true" => Ok(Some(true)),
            "false" => Ok(Some(false)),
            _ => Err(format!("invalid boolean for field {key}")),
        },
        Some(_) => Err(format!("invalid boolean for field {key}")),
    }
}

/// MCP supplies an object; the CLI supplies a JSON string parsed by
/// `fields_from_matches`. A malformed string surfaces as `invalid_input`
/// instead of a panic.
fn f_opt_json(fields: &Map<String, Value>, key: &str) -> Result<Option<Value>, String> {
    match fields.get(key) {
        None => Ok(None),
        Some(Value::Object(_)) => Ok(Some(fields[key].clone())),
        Some(Value::String(text)) => serde_json::from_str::<Value>(text)
            .map(Some)
            .map_err(|error| format!("invalid JSON for field {key}: {error}")),
        Some(_) => Err(format!("field {key} must be an object")),
    }
}

fn f_bool(fields: &Map<String, Value>, key: &str) -> Result<bool, String> {
    if let Some(value) = fields.get(key).and_then(Value::as_bool) {
        return Ok(value);
    }
    match fields.get(key).and_then(Value::as_str) {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        _ => Err(format!("missing or invalid boolean {key}")),
    }
}

fn f_list(fields: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    if let Some(values) = fields.get(key).and_then(Value::as_array) {
        let result = values
            .iter()
            .map(|value| value.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>();
        return result.ok_or_else(|| format!("invalid list {key}"));
    }
    f_str(fields, key).map(|value| vec![value])
}

fn paths_from(fields: &Map<String, Value>) -> Result<(PathBuf, PathBuf), String> {
    Ok((
        PathBuf::from(f_str(fields, "path")?),
        PathBuf::from(f_str(fields, "output_path")?),
    ))
}

/// Reject argument keys the selected tool does not declare. An unknown
/// key would otherwise be ignored while its intended effect silently
/// falls back to a default (for example a misspelled
/// `delete_cropped_pixel` discarding pixels the caller asked to keep).
fn reject_unknown_fields(name: &str, fields: &Map<String, Value>) -> Result<(), String> {
    let Some(spec) = SPECS.iter().find(|spec| spec.tool == name) else {
        return Ok(());
    };
    let unknown: Vec<&str> = fields
        .keys()
        .map(String::as_str)
        .filter(|key| !spec.fields.iter().any(|field| field.name == *key))
        .collect();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unknown argument(s) for {name}: {}",
            unknown.join(", ")
        ))
    }
}

fn operation_from_fields(name: &str, fields: &Map<String, Value>) -> Result<Operation, String> {
    reject_unknown_fields(name, fields)?;
    if name == "inspect_document" {
        return Ok(Operation::Inspect {
            path: PathBuf::from(f_str(fields, "path")?),
        });
    }
    if name == "create_document" {
        return Ok(Operation::CreateDocument {
            document_id: f_str(fields, "document_id")?,
            name: f_str(fields, "name")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            output: PathBuf::from(f_str(fields, "output_path")?),
        });
    }
    let (path, output) = paths_from(fields)?;
    let layer = || f_str(fields, "layer_id");
    let ids = || f_list(fields, "layer_ids");
    Ok(match name {
        "inspect_document" => Operation::Inspect { path },
        "save_document" => Operation::Save { path, output },
        "set_layer_visibility" => Operation::SetLayerVisibility {
            path,
            layer_id: layer()?,
            visible: f_bool(fields, "visible")?,
            output,
        },
        "set_layer_opacity" => Operation::SetLayerOpacity {
            path,
            layer_id: layer()?,
            opacity: f_num(fields, "opacity")?,
            output,
        },
        "rename_layer" => Operation::RenameLayer {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            output,
        },
        "reorder_layer" => Operation::ReorderLayer {
            path,
            layer_id: layer()?,
            to: {
                let value = f_num(fields, "to")?;
                if !value.is_finite()
                    || value < 0.0
                    || value.fract() != 0.0
                    || value > usize::MAX as f64
                {
                    return Err("to must be a non-negative integer".to_owned());
                }
                value as usize
            },
            output,
        },
        "set_layer_locked" => Operation::SetLayerLocked {
            path,
            layer_id: layer()?,
            lock: f_str(fields, "lock")?,
            locked: f_bool(fields, "locked")?,
            output,
        },
        "set_layer_blend_mode" => Operation::SetLayerBlendMode {
            path,
            layer_id: layer()?,
            mode: f_str(fields, "mode")?,
            output,
        },
        "set_background_flag" => Operation::SetBackgroundFlag {
            path,
            layer_id: layer()?,
            output,
        },
        "delete_layer" => Operation::DeleteLayer {
            path,
            layer_id: layer()?,
            output,
        },
        "add_layer" => Operation::AddLayer {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            output,
        },
        "transform_layer" => Operation::TransformLayer {
            path,
            layer_id: layer()?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            scale_x: f_num(fields, "scale_x")?,
            scale_y: f_num(fields, "scale_y")?,
            rotation: f_num(fields, "rotation")?,
            flip_h: f_bool(fields, "flip_h")?,
            flip_v: f_bool(fields, "flip_v")?,
            output,
        },
        "set_layer_adjustment" => Operation::SetLayerAdjustment {
            path,
            layer_id: layer()?,
            brightness: f_num(fields, "brightness")?,
            contrast: f_num(fields, "contrast")?,
            saturation: f_num(fields, "saturation")?,
            output,
        },
        "clear_layer_adjustment" => Operation::ClearLayerAdjustment {
            path,
            layer_id: layer()?,
            output,
        },
        "resize_canvas" => Operation::ResizeCanvas {
            path,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            output,
        },
        "crop_canvas" => Operation::CropCanvas {
            path,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            output,
        },
        "select_all" => Operation::SelectAll { path, output },
        "clear_selection" => Operation::ClearSelection { path, output },
        "set_selection" => Operation::SetSelection {
            path,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            angle: f_num(fields, "angle")?,
            output,
        },
        "set_layers_visibility" => Operation::SetLayersVisibility {
            path,
            layer_ids: ids()?,
            visible: f_bool(fields, "visible")?,
            output,
        },
        "set_layers_opacity" => Operation::SetLayersOpacity {
            path,
            layer_ids: ids()?,
            opacity: f_num(fields, "opacity")?,
            output,
        },
        "set_layers_locked" => Operation::SetLayersLocked {
            path,
            layer_ids: ids()?,
            locked: f_bool(fields, "locked")?,
            output,
        },
        "set_layers_blend_mode" => Operation::SetLayersBlendMode {
            path,
            layer_ids: ids()?,
            mode: f_str(fields, "mode")?,
            output,
        },
        "duplicate_layer" => Operation::DuplicateLayer {
            path,
            layer_id: layer()?,
            new_id: f_str(fields, "new_id")?,
            output,
        },
        "merge_down" => Operation::MergeDown {
            path,
            layer_id: layer()?,
            new_id: f_str(fields, "new_id")?,
            output,
        },
        "merge_selected" => Operation::MergeSelected {
            path,
            layer_ids: ids()?,
            new_id: f_str(fields, "new_id")?,
            output,
        },
        "flatten" => Operation::Flatten {
            path,
            new_id: f_str(fields, "new_id")?,
            output,
        },
        "rasterize_layer" => Operation::RasterizeLayer {
            path,
            layer_id: layer()?,
            output,
        },
        "apply_basic_adjustment" => Operation::ApplyBasicAdjustment {
            path,
            layer_id: layer()?,
            output,
        },
        "apply_crop" => Operation::ApplyCrop {
            path,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            rotation: f_opt_num(fields, "rotation")?,
            target_width: f_opt_num(fields, "target_width")?,
            target_height: f_opt_num(fields, "target_height")?,
            delete_cropped_pixels: f_opt_bool(fields, "delete_cropped_pixels")?,
            fill_background: f_opt_str(fields, "fill_background")?,
            output,
        },
        "render_document" => Operation::Render { path, output },
        "duplicate_layers" => Operation::DuplicateLayers {
            path,
            layer_ids: ids()?,
            new_layer_ids: f_list(fields, "new_layer_ids")?,
            output,
        },
        "delete_layers" => Operation::DeleteLayers {
            path,
            layer_ids: ids()?,
            output,
        },
        "invert_selection" => Operation::InvertSelection { path, output },
        "add_text_layer" => Operation::AddTextLayer {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            content: f_str(fields, "content")?,
            font_family: f_str(fields, "font_family")?,
            font_size: f_num(fields, "font_size")?,
            color: f_str(fields, "color")?,
            font_weight: f_opt_num(fields, "font_weight")?,
            font_style: f_opt_str(fields, "font_style")?,
            align: f_opt_str(fields, "align")?,
            line_height: f_opt_num(fields, "line_height")?,
            letter_spacing: f_opt_num(fields, "letter_spacing")?,
            box_mode: f_opt_str(fields, "box_mode")?,
            box_width: f_opt_num(fields, "box_width")?,
            box_height: f_opt_num(fields, "box_height")?,
            stroke_width: f_opt_num(fields, "stroke_width")?,
            stroke_color: f_opt_str(fields, "stroke_color")?,
            stroke_align: f_opt_str(fields, "stroke_align")?,
            underline: f_opt_bool(fields, "underline")?,
            strikethrough: f_opt_bool(fields, "strikethrough")?,
            uppercase: f_opt_bool(fields, "uppercase")?,
            output,
        },
        "add_shape_layer" => Operation::AddShapeLayer {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            kind: f_str(fields, "kind")?,
            radius: f_opt_num(fields, "radius")?,
            fill_color: f_opt_str(fields, "fill_color")?,
            fill_gradient: f_opt_json(fields, "fill_gradient")?,
            stroke_color: f_opt_str(fields, "stroke_color")?,
            stroke_width: f_opt_num(fields, "stroke_width")?,
            stroke_enabled: f_opt_bool(fields, "stroke_enabled")?,
            arrow_head: f_opt_bool(fields, "arrow_head")?,
            output,
        },
        "add_image_layer" => Operation::AddImageLayer {
            path,
            image: PathBuf::from(f_str(fields, "image")?),
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            output,
        },
        "paint_gradient" => Operation::PaintGradient {
            path,
            layer_id: layer()?,
            name: f_str(fields, "name")?,
            x: f_num(fields, "x")?,
            y: f_num(fields, "y")?,
            width: f_num(fields, "width")?,
            height: f_num(fields, "height")?,
            gradient: f_opt_json(fields, "gradient")?
                .ok_or_else(|| "missing or invalid field gradient".to_owned())?,
            output,
        },
        other => return Err(format!("unknown operation {other}")),
    })
}

struct LiveParams {
    handshake: PathBuf,
    method: String,
    params: Value,
}

struct Parsed {
    tool: Option<&'static str>,
    json: bool,
    op: Option<Operation>,
    live: Option<LiveParams>,
    destructive: Option<(String, Map<String, Value>, bool)>,
    allow_destructive: bool,
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
}

fn roots(matches: &ArgMatches, name: &str) -> Vec<PathBuf> {
    matches
        .get_many::<String>(name)
        .map(|values| values.map(PathBuf::from).collect())
        .unwrap_or_default()
}

fn parse_args(args: &[String]) -> Result<Parsed, clap::Error> {
    let matches = cli().try_get_matches_from(args.iter().cloned())?;
    let Some((name, subcommand)) = matches.subcommand() else {
        return Err(clap::Error::raw(
            ErrorKind::MissingSubcommand,
            "missing operation",
        ));
    };
    if name == "mcp" {
        return Ok(Parsed {
            tool: None,
            json: false,
            op: None,
            live: None,
            destructive: None,
            read_roots: roots(subcommand, "read-root"),
            write_roots: roots(subcommand, "write-root"),
            allow_destructive: subcommand.get_flag("allow-destructive"),
        });
    }
    if name == "live" {
        let mut params = Map::new();
        if let Some(layer) = subcommand.get_one::<String>("layer") {
            params.insert("layer_id".to_owned(), json!(layer));
        }
        if let Some(visible) = subcommand.get_one::<String>("visible") {
            params.insert("visible".to_owned(), json!(visible == "true"));
        }
        if let Some(name) = subcommand.get_one::<String>("name") {
            params.insert("name".to_owned(), json!(name));
        }
        if let Some(locked) = subcommand.get_one::<String>("locked") {
            params.insert("locked".to_owned(), json!(locked == "true"));
        }
        if let Some(mode) = subcommand.get_one::<String>("mode") {
            params.insert("mode".to_owned(), json!(mode));
        }
        if let Some(opacity) = subcommand.get_one::<String>("opacity") {
            match opacity.parse::<f64>() {
                Ok(value) if value.is_finite() => {
                    params.insert("opacity".to_owned(), json!(value));
                }
                _ => {
                    return Err(clap::Error::raw(
                        ErrorKind::InvalidValue,
                        "opacity must be a finite number",
                    ));
                }
            }
        }
        if let Some(to) = subcommand.get_one::<String>("to") {
            match to.parse::<u64>() {
                Ok(value) => {
                    params.insert("to".to_owned(), json!(value));
                }
                Err(_) => {
                    return Err(clap::Error::raw(
                        ErrorKind::InvalidValue,
                        "to must be a non-negative integer",
                    ));
                }
            }
        }
        for key in [
            "x",
            "y",
            "width",
            "height",
            "angle",
            "rotation",
            "scale-x",
            "scale-y",
            "brightness",
            "contrast",
            "saturation",
            "zoom",
        ] {
            if let Some(value) = subcommand.get_one::<String>(key) {
                match value.parse::<f64>() {
                    Ok(number) if number.is_finite() => {
                        params.insert(key.replace('-', "_"), json!(number));
                    }
                    _ => {
                        return Err(clap::Error::raw(
                            ErrorKind::InvalidValue,
                            "numeric values must be finite",
                        ));
                    }
                }
            }
        }
        for key in ["flip-h", "flip-v", "delete-cropped-pixels"] {
            if let Some(value) = subcommand.get_one::<String>(key) {
                params.insert(key.replace('-', "_"), json!(value == "true"));
            }
        }
        if let Some(version) = subcommand.get_one::<String>("expected-version") {
            match version.parse::<u64>() {
                Ok(value) => {
                    params.insert("expected_version".to_owned(), json!(value));
                }
                Err(_) => {
                    return Err(clap::Error::raw(
                        ErrorKind::InvalidValue,
                        "expected-version must be a non-negative integer",
                    ));
                }
            }
        }
        if let Some(document_id) = subcommand.get_one::<String>("document-id") {
            params.insert("document_id".to_owned(), json!(document_id));
        }
        if let Some(generation) = subcommand.get_one::<String>("session-generation") {
            let generation: u64 = generation.parse().map_err(|_| {
                clap::Error::raw(
                    ErrorKind::InvalidValue,
                    "session-generation must be a non-negative integer",
                )
            })?;
            params.insert("session_generation".to_owned(), json!(generation));
        }
        return Ok(Parsed {
            tool: None,
            json: false,
            op: None,
            destructive: None,
            allow_destructive: false,
            live: Some(LiveParams {
                handshake: PathBuf::from(subcommand.get_one::<String>("handshake").ok_or_else(
                    || clap::Error::raw(ErrorKind::InvalidValue, "handshake is required"),
                )?),
                method: subcommand
                    .get_one::<String>("method")
                    .ok_or_else(|| clap::Error::raw(ErrorKind::InvalidValue, "method is required"))?
                    .clone(),
                params: Value::Object(params),
            }),
            read_roots: Vec::new(),
            write_roots: Vec::new(),
        });
    }
    let spec = SPECS.iter().find(|spec| spec.cli == name).ok_or_else(|| {
        clap::Error::raw(
            ErrorKind::InvalidSubcommand,
            format!("unknown operation {name}"),
        )
    })?;
    let fields = fields_from_matches(spec, subcommand);
    if destructive::is_destructive(spec.tool) {
        return Ok(Parsed {
            tool: Some(spec.tool),
            json: subcommand.get_flag("json"),
            op: None,
            live: None,
            destructive: Some((
                spec.tool.to_owned(),
                fields,
                subcommand.get_flag("allow-destructive"),
            )),
            allow_destructive: false,
            read_roots: roots(subcommand, "read-root"),
            write_roots: roots(subcommand, "write-root"),
        });
    }
    let op = operation_from_fields(spec.tool, &fields)
        .map_err(|message| clap::Error::raw(ErrorKind::InvalidValue, message))?;
    let inspect = spec.tool == "inspect_document";
    Ok(Parsed {
        tool: Some(spec.tool),
        json: inspect || subcommand.get_flag("json"),
        op: Some(op),
        live: None,
        destructive: None,
        allow_destructive: false,
        read_roots: roots(subcommand, "read-root"),
        write_roots: if inspect {
            Vec::new()
        } else {
            roots(subcommand, "write-root")
        },
    })
}

struct DestructiveEffect<'a> {
    name: &'a str,
    recovery_id: Option<&'a str>,
}

fn destructive_effect(result: &Value) -> Option<DestructiveEffect<'_>> {
    let object = result.get("result")?.as_object()?;
    let name = ["deleted", "overwritten", "restored"]
        .into_iter()
        .find(|key| object.get(*key).and_then(Value::as_bool) == Some(true))?;
    let recovery_id = object.get("entry_id").and_then(Value::as_str);
    Some(DestructiveEffect { name, recovery_id })
}

fn emit(result: &Value, json_mode: bool) -> ExitCode {
    let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if json_mode {
        println!(
            "{}",
            serde_json::to_string(result).unwrap_or_else(|_| result.to_string())
        );
    } else if ok {
        let operation = result
            .get("operation")
            .and_then(Value::as_str)
            .unwrap_or("operation");
        let changed = result
            .get("changed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if operation == "prepare_destructive" {
            let path = result
                .get("result")
                .and_then(|value| value.get("path"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let token = result
                .get("result")
                .and_then(|value| value.get("confirmation_token"))
                .and_then(Value::as_str)
                .unwrap_or("");
            println!("{operation}: ok, changed={changed}, path={path}, confirmation_token={token}");
        } else if let Some(effect) = destructive_effect(result) {
            // A destructive result names its effect and recovery id under
            // `result`; the top-level `changed` field does not exist. Print the
            // real effect so a plain caller can still recover the file.
            match effect.recovery_id {
                Some(entry_id) => println!(
                    "{operation}: ok, effect={}, recovery_id={entry_id}",
                    effect.name
                ),
                None => println!("{operation}: ok, effect={}", effect.name),
            }
        } else {
            match result.get("output_path").and_then(Value::as_str) {
                Some(path) => println!("{operation}: ok, changed={changed}, output={path}"),
                None => println!("{operation}: ok, changed={changed}"),
            }
        }
    } else if let Some(error) = result.get("error") {
        let code = error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("internal");
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("operation failed");
        let next = error
            .get("next_action")
            .and_then(Value::as_str)
            .unwrap_or("retry");
        eprintln!("{code}: {message}\nNext: {next}");
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn fail(operation: &str, message: &str) -> ExitCode {
    let error = OperationError {
        code: "invalid_input",
        message: message.to_owned(),
        next_action: "Check the operation, flags, and paths, then retry.",
    };
    emit(&error.to_result(operation), true)
}

/// True when the raw arguments select the MCP subcommand. Used on the parse
/// error path, where no parsed command is available to inspect.
fn is_mcp_invocation(args: &[String]) -> bool {
    args.get(1).is_some_and(|value| value == "mcp")
}

/// Collect the process arguments without panicking on a non-Unicode value.
/// Both MCP and CLI paths need plain strings, so reject that input here.
fn collect_args(raw: Vec<std::ffi::OsString>) -> Result<Vec<String>, String> {
    raw.into_iter()
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "arguments must be valid Unicode".to_owned())
        })
        .collect()
}

fn schema_for(spec: &Spec) -> Map<String, Value> {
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

fn annotations_for(tool: &str) -> ToolAnnotations {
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
    ) || destructive::is_destructive(tool);
    let idempotent = (tool.starts_with("set_") || tool.starts_with("clear_"))
        && !matches!(tool, "set_selection" | "clear_selection");
    ToolAnnotations::new()
        .read_only(read_only)
        .destructive(destructive && !read_only)
        .idempotent(idempotent && !read_only)
        .open_world(false)
}

fn live_annotations() -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(false)
        .destructive(true)
        .idempotent(false)
        .open_world(false)
}

const LIVE_CALL_TOOL: &str = "live_call";
const LIVE_CALL_ABOUT: &str = "Run one live editor operation through the opt-in handshake";
const LIVE_CALL_FIELDS: &[&str] = &["handshake", "method", "params"];
const LIVE_METHODS: &[&str] = &[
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

fn live_call_schema() -> Map<String, Value> {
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

const DOCUMENTS_URI: &str = "photrez://documents";
const COMMANDS_URI: &str = "photrez://commands";
const CAPABILITIES_URI: &str = "photrez://capabilities";
const ROOTS_URI: &str = "photrez://roots";

/// Enumerate through handles opened once at startup. A pathname swap after
/// startup cannot redirect this listing to another directory.
///
/// The reported path joins the configured root with the entry name. If a root
/// path is replaced after startup, the listing still comes from the startup
/// handle while that path resolves to the replacement. Reads re-canonicalize
/// the path and must stay at or below a configured root, so a swap can mislabel
/// an authorized file but cannot reach outside the roots.
fn documents_resource(read_roots: &[PathBuf], read_dirs: &[Dir]) -> Value {
    let mut documents = Vec::new();
    for (root, dir) in read_roots.iter().zip(read_dirs.iter()) {
        let Ok(entries) = dir.entries() else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let is_ptz = Path::new(&name)
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case("ptz"));
            if !is_ptz {
                continue;
            }
            // Reads reject nonregular entries, so the inventory must not list a
            // directory that happens to carry the extension.
            let Ok(metadata) = dir.symlink_metadata(&name) else {
                continue;
            };
            if !metadata.file_type().is_file() {
                continue;
            }
            // A lossy path can name a different file, so only a path that
            // round-trips through JSON is listed.
            let path = root.join(&name);
            let Some(path) = path.to_str() else {
                continue;
            };
            documents.push(json!({"path": path, "bytes": metadata.len()}));
        }
    }
    documents.sort_by(|left, right| left["path"].as_str().cmp(&right["path"].as_str()));
    json!({"read_roots": read_roots, "documents": documents})
}

/// Specs exposed by `tools/list`. Resources use this same list so they never
/// advertise a tool the server hides.
fn enabled_specs(allow_destructive: bool) -> Vec<&'static Spec> {
    SPECS
        .iter()
        .filter(|spec| allow_destructive || !destructive::is_destructive(spec.tool))
        .collect()
}

fn commands_resource(allow_destructive: bool) -> Value {
    let mut commands: Vec<Value> = enabled_specs(allow_destructive)
        .iter()
        .map(|spec| {
            let schema = schema_for(spec);
            let fields: Vec<Value> = spec
                .fields
                .iter()
                .map(|field| {
                    json!({
                        "name": field.name,
                        "type": schema["properties"][field.name]["type"],
                        "description": field.desc,
                    })
                })
                .collect();
            json!({
                "tool": spec.tool,
                "name": spec.cli,
                "description": spec.about,
                "fields": fields,
            })
        })
        .collect();
    // live_call is part of tools/list, so the catalog carries it too.
    let live_schema = live_call_schema();
    let live_fields: Vec<Value> = LIVE_CALL_FIELDS
        .iter()
        .map(|name| {
            json!({
                "name": name,
                "type": live_schema["properties"][*name]["type"],
                "description": live_schema["properties"][*name]["description"],
            })
        })
        .collect();
    commands.push(json!({
        "tool": LIVE_CALL_TOOL,
        "name": LIVE_CALL_TOOL,
        "description": LIVE_CALL_ABOUT,
        "fields": live_fields,
    }));
    json!({"count": commands.len(), "commands": commands})
}

fn capabilities_resource(
    read_roots: &[PathBuf],
    write_roots: &[PathBuf],
    allow_destructive: bool,
) -> Value {
    json!({
        "supported_protocol": "2026-07-28",
        "transport": "stdio",
        // One entry per enabled spec plus live_call, matching tools/list.
        "operations": enabled_specs(allow_destructive).len() + 1,
        "read_roots": read_roots.len(),
        "write_roots": write_roots.len(),
        "write_policy": "no-replace",
        // Ordinary writes never replace an output. Destructive overwrite is a
        // separate, token-bound exception that exists only with the flag.
        "write_policy_exception": if allow_destructive {
            "overwrite_file replaces a target only with a token from prepare_destructive"
        } else {
            "none"
        },
        "supports": ["tools", "resources"],
        "session": true,
        "live_transport": "loopback",
        "live_methods": LIVE_METHODS,
        "live_note": "Live control is opt-in. The editor writes a handshake file when launched for live access; pass its path to live_call.",
    })
}

fn roots_resource(read_roots: &[PathBuf], write_roots: &[PathBuf]) -> Value {
    json!({"read": read_roots, "write": write_roots})
}

#[derive(Clone)]
struct AgentServer {
    agent: Arc<Agent>,
    read_roots: Arc<Vec<PathBuf>>,
    read_dirs: Arc<Vec<Dir>>,
    write_roots: Arc<Vec<PathBuf>>,
    allow_destructive: bool,
}

impl ServerHandler for AgentServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
    }

    async fn list_resources(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(ListResourcesResult {
            resources: vec![
                Resource::new(DOCUMENTS_URI, "document-inventory"),
                Resource::new(COMMANDS_URI, "command-catalog"),
                Resource::new(CAPABILITIES_URI, "capabilities"),
                Resource::new(ROOTS_URI, "roots"),
            ],
            ..Default::default()
        })
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let uri = request.uri.clone();
        if !matches!(
            uri.as_str(),
            DOCUMENTS_URI | COMMANDS_URI | CAPABILITIES_URI | ROOTS_URI
        ) {
            return Err(McpError::invalid_params(
                "resource not found",
                Some(json!({"uri": uri})),
            ));
        }
        // Resource reads touch the filesystem. Keep them off the current-thread
        // runtime so a slow directory scan cannot stall unrelated requests.
        let read_roots = self.read_roots.clone();
        let read_dirs = self.read_dirs.clone();
        let write_roots = self.write_roots.clone();
        let allow_destructive = self.allow_destructive;
        let value = tokio::task::spawn_blocking(move || match uri.as_str() {
            DOCUMENTS_URI => documents_resource(&read_roots, &read_dirs),
            COMMANDS_URI => commands_resource(allow_destructive),
            CAPABILITIES_URI => capabilities_resource(&read_roots, &write_roots, allow_destructive),
            ROOTS_URI => roots_resource(&read_roots, &write_roots),
            _ => Value::Null,
        })
        .await
        .map_err(|error| {
            McpError::invalid_params(format!("resource task failed: {error}"), None)
        })?;
        let text = serde_json::to_string(&value).unwrap_or_else(|_| value.to_string());
        Ok(ReadResourceResult::new(vec![ResourceContents::text(text, &request.uri)]).into())
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let mut tools: Vec<Tool> = enabled_specs(self.allow_destructive)
            .iter()
            .map(|spec| {
                Tool::new(spec.tool, spec.about, Arc::new(schema_for(spec)))
                    .with_annotations(annotations_for(spec.tool))
            })
            .collect();
        tools.push(
            Tool::new(
                LIVE_CALL_TOOL,
                LIVE_CALL_ABOUT,
                Arc::new(live_call_schema()),
            )
            .with_annotations(live_annotations()),
        );
        Ok(ListToolsResult {
            tools,
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.as_ref();
        let fields = request.arguments.clone().unwrap_or_default();
        if destructive::is_destructive(name) {
            // Destructive work does blocking filesystem I/O; keep it off the
            // runtime thread like the live bridge request.
            let tool = name.to_owned();
            let read_roots = self.read_roots.clone();
            let write_roots = self.write_roots.clone();
            let allow_destructive = self.allow_destructive;
            let fields = fields.clone();
            let value = tokio::task::spawn_blocking(move || {
                destructive::execute(&tool, &fields, allow_destructive, &read_roots, &write_roots)
            })
            .await
            .map_err(|error| {
                McpError::invalid_params(format!("destructive task failed: {error}"), None)
            })?;
            let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let text = serde_json::to_string(&value).unwrap_or_else(|_| value.to_string());
            return Ok(if ok {
                CallToolResult::success(vec![ContentBlock::text(text)]).into()
            } else {
                CallToolResult::error(vec![ContentBlock::text(text)]).into()
            });
        }
        if name == LIVE_CALL_TOOL {
            let handshake = fields
                .get("handshake")
                .and_then(Value::as_str)
                .ok_or_else(|| McpError::invalid_params("handshake is required", None))?;
            let method = fields
                .get("method")
                .and_then(Value::as_str)
                .ok_or_else(|| McpError::invalid_params("method is required", None))?;
            if !LIVE_METHODS.contains(&method) {
                return Err(McpError::invalid_params("unknown live method", None));
            }
            let params = fields.get("params").cloned().unwrap_or_else(|| json!({}));
            // A configured root can be repointed after startup. Refuse the
            // handshake read unless every configured root still names the
            // directory opened at startup, so a pathname swap cannot redirect
            // the token read to another listener.
            for (root, dir) in self.read_roots.iter().zip(self.read_dirs.iter()) {
                if !root_still_names(root, dir) {
                    return Err(McpError::invalid_params(
                        "a configured read root no longer names the directory opened at startup; restart the agent",
                        None,
                    ));
                }
            }
            let files = RootFileIo::new(self.read_roots.as_slice(), &[]).map_err(|error| {
                McpError::invalid_params(format!("invalid read roots: {error}"), None)
            })?;
            let handshake_path = files
                .authorize_input(Path::new(handshake))
                .map_err(|error| {
                    McpError::invalid_params(
                        format!("handshake path is outside the configured read roots: {error}"),
                        None,
                    )
                })?;
            // Red: authorize_input followed by a separate path open let an
            // ancestor swap escape the read root, and a FIFO could block the
            // open before the size bound applied. Green: read_approved re-checks
            // the path against the roots and uses the handle-bound, non-blocking
            // regular-file reader.
            let contents = read_handshake_under_root(&files, &handshake_path)
                .map_err(|message| McpError::invalid_params(message, None))?;
            // The bridge read is blocking. Run it on the blocking pool so a
            // stalled editor cannot stop unrelated MCP requests on this runtime.
            let value = tokio::task::spawn_blocking({
                let method = method.to_owned();
                let params = params.clone();
                move || request_live(&contents, &method, &params)
            })
            .await
            .map_err(|error| {
                McpError::invalid_params(format!("bridge request task failed: {error}"), None)
            })?;
            // Red: a write that timed out was reported as invalid_params, which
            // tells the client its input was rejected and nothing was applied.
            // The editor may still apply a write that arrived before the reply
            // was lost. Green: report an unknown outcome for a timed-out write
            // instead of a parameter rejection.
            let value = match value {
                Ok(value) => value,
                Err(failure) => {
                    if is_live_write(method) && matches!(failure, LiveFailure::Unknown(_)) {
                        let payload = json!({
                            "ok": false,
                            "error": {
                                "code": "unknown_outcome",
                                "message": failure.message(),
                            },
                            "write_may_have_applied": true,
                        });
                        return Ok(CallToolResult::error(vec![ContentBlock::text(
                            payload.to_string(),
                        )])
                        .into());
                    }
                    return Err(McpError::invalid_params(failure.message().to_owned(), None));
                }
            };
            let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let text = serde_json::to_string(&value).unwrap_or_else(|_| value.to_string());
            return Ok(if ok {
                CallToolResult::success(vec![ContentBlock::text(text)]).into()
            } else {
                CallToolResult::error(vec![ContentBlock::text(text)]).into()
            });
        }
        let operation = operation_from_fields(name, &fields)
            .map_err(|message| McpError::invalid_params(message, None))?;
        // A headless operation renders and writes a document. Run it on the
        // blocking pool so a large render cannot stall unrelated MCP requests.
        let agent = self.agent.clone();
        let result = tokio::task::spawn_blocking(move || agent.run(operation))
            .await
            .map_err(|error| {
                McpError::invalid_params(format!("operation task failed: {error}"), None)
            })?;
        let value = match result {
            Ok(value) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string(&value).unwrap_or_else(|_| value.to_string()),
            )]),
            Err(error) => {
                let value = error.to_result(name);
                CallToolResult::error(vec![ContentBlock::text(
                    serde_json::to_string(&value).unwrap_or_else(|_| value.to_string()),
                )])
            }
        };
        Ok(value.into())
    }
}

fn run_mcp(
    agent: Agent,
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
    allow_destructive: bool,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start tokio runtime: {error}"))?;
    // Open one handle per read root before serving. The document inventory
    // later enumerates through these handles, not through the path names.
    let read_dirs = read_roots
        .iter()
        .map(|root| {
            let canonical = fs::canonicalize(root)
                .map_err(|error| format!("cannot open read root {}: {error}", root.display()))?;
            Dir::open_ambient_dir(&canonical, cap_std::ambient_authority())
                .map_err(|error| format!("cannot open read root {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    runtime.block_on(async {
        let server = AgentServer {
            agent: Arc::new(agent),
            read_roots: Arc::new(read_roots),
            read_dirs: Arc::new(read_dirs),
            write_roots: Arc::new(write_roots),
            allow_destructive,
        }
        .serve(stdio())
        .await
        .map_err(|error| format!("cannot start MCP server: {error}"))?;
        server
            .waiting()
            .await
            .map(|_| ())
            .map_err(|error| format!("MCP server stopped: {error}"))
    })
}

const MAX_HANDSHAKE_BYTES: u64 = 64 * 1024;
const LIVE_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_LIVE_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// A write that timed out may still land in the editor. Keep that case apart
/// from a refusal so no caller reports it as rejected input.
#[derive(Debug)]
enum LiveFailure {
    /// The request was refused, or never left this process. Nothing was applied.
    Rejected(String),
    /// The request was sent, but no reply arrived. A write may still apply.
    Unknown(String),
}

impl LiveFailure {
    fn message(&self) -> &str {
        match self {
            Self::Rejected(message) | Self::Unknown(message) => message,
        }
    }
}

fn is_live_write(method: &str) -> bool {
    !matches!(
        method,
        "state" | "viewport_state" | "viewport-state" | "ui-snapshot" | "ui_snapshot"
    )
}

fn field_value_start<'a>(prefix: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let needle = format!("\"{key}\":");
    let at = prefix
        .windows(needle.len())
        .position(|window| window == needle.as_bytes())?
        + needle.len();
    let rest = &prefix[at..];
    let skip = rest.iter().position(|byte| !byte.is_ascii_whitespace())?;
    Some(&rest[skip..])
}

fn json_string_field_after(prefix: &[u8], key: &str) -> Option<String> {
    let rest = field_value_start(prefix, key)?;
    if rest.first() != Some(&b'"') {
        return None;
    }
    let mut escaped = false;
    for (index, byte) in rest.iter().enumerate().skip(1) {
        if escaped {
            escaped = false;
        } else if *byte == b'\\' {
            escaped = true;
        } else if *byte == b'"' {
            return serde_json::from_slice(&rest[..=index]).ok();
        }
    }
    None
}

fn json_u64_field_after(prefix: &[u8], key: &str) -> Option<u64> {
    let rest = field_value_start(prefix, key)?;
    let end = rest
        .iter()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(rest.len());
    std::str::from_utf8(&rest[..end]).ok()?.parse().ok()
}

fn read_live_response(
    stream: &mut TcpStream,
    method: &str,
    deadline: Instant,
    limit: usize,
) -> Result<Value, LiveFailure> {
    let timeout_message = || {
        if is_live_write(method) {
            "timed out waiting for the editor bridge response after the write was sent"
        } else {
            "timed out waiting for the editor bridge response"
        }
        .to_owned()
    };
    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    // Red: every read rescanned all buffered bytes for a newline, so a long
    // frame cost O(n^2). Green: find the newline once in the new chunk and
    // check the byte limit against that first frame.
    let mut first_newline: Option<usize> = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(LiveFailure::Unknown(timeout_message()));
        }
        stream.set_read_timeout(Some(remaining)).map_err(|error| {
            LiveFailure::Unknown(format!("cannot set bridge read timeout: {error}"))
        })?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                let start = response.len();
                response.extend_from_slice(&chunk[..count]);
                if first_newline.is_none() {
                    first_newline = response[start..]
                        .iter()
                        .position(|byte| *byte == b'\n')
                        .map(|at| start + at);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(LiveFailure::Unknown(timeout_message()));
            }
            Err(error) => {
                return Err(LiveFailure::Unknown(format!(
                    "cannot read the editor bridge response: {error}"
                )));
            }
        }
        let end = first_newline.unwrap_or(response.len());
        if end > limit || first_newline.is_some() {
            break;
        }
    }
    // EOF also ends a frame; the editor may close after writing JSON.
    let end = first_newline.unwrap_or(response.len());
    if end > limit {
        if method == "state" {
            let prefix = &response[..limit];
            if let (Some(document_id), Some(document_version), Some(session_generation)) = (
                json_string_field_after(prefix, "document_id"),
                json_u64_field_after(prefix, "document_version"),
                json_u64_field_after(prefix, "session_generation"),
            ) {
                // The pixel array is the oversized part. Return its metadata
                // and a bounded preview so the next write still has the full
                // document binding (id, version and session generation).
                return Ok(json!({
                    "ok": true,
                    "result": {
                        "document_id": document_id,
                        "document_version": document_version,
                        "session_generation": session_generation,
                        "pixels_truncated": true,
                        "render_bytes": [],
                    }
                }));
            }
        }
        return Err(LiveFailure::Unknown(
            "editor bridge response is too large".to_owned(),
        ));
    }
    let response = std::str::from_utf8(&response[..end])
        .map_err(|error| LiveFailure::Unknown(format!("invalid bridge response: {error}")))?;
    serde_json::from_str(response.trim())
        .map_err(|error| LiveFailure::Unknown(format!("invalid bridge response: {error}")))
}

// Read a handshake through the same root-authorized path as any other input.
// The reader opens every component against a trusted handle and rejects a
// non-regular entry (including a FIFO) before it reads.
fn read_handshake_under_root(files: &RootFileIo, handshake_path: &Path) -> Result<String, String> {
    let bytes = files
        .read_approved(handshake_path, MAX_HANDSHAKE_BYTES)
        .map_err(|error| format!("cannot read handshake file: {error}"))?;
    String::from_utf8(bytes).map_err(|error| format!("cannot read handshake file: {error}"))
}

/// Must match `agent_bridge::challenge_proof`. The token has 128 random bits,
/// so a listener that cannot read the owner-only handshake file cannot forge
/// this digest. No new dependency is needed for this proof.
fn live_challenge_proof(token: &str, nonce: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    nonce.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn request_live(handshake: &str, method: &str, params: &Value) -> Result<Value, LiveFailure> {
    let handshake: Value = serde_json::from_str(handshake)
        .map_err(|error| LiveFailure::Rejected(format!("invalid handshake file: {error}")))?;
    let session = handshake
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let token = handshake.get("token").and_then(Value::as_str).unwrap_or("");
    let port = handshake.get("port").and_then(Value::as_u64).unwrap_or(0);
    if session.is_empty() || token.is_empty() || port == 0 {
        return Err(LiveFailure::Rejected(
            "handshake file is missing session, token, or port".to_owned(),
        ));
    }
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).map_err(|error| {
        LiveFailure::Rejected(format!("cannot reach the editor bridge: {error}"))
    })?;
    stream
        .set_write_timeout(Some(LIVE_RESPONSE_TIMEOUT))
        .map_err(|error| {
            LiveFailure::Rejected(format!("cannot set bridge write timeout: {error}"))
        })?;
    // Prove the peer owns the session token before sending any request
    // parameters. The challenge carries only a fresh nonce, so a different
    // listener on the handshake port cannot answer it.
    let nonce = format!(
        "n{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let challenge = format!("{}\n", json!({"method": "challenge", "nonce": nonce}));
    stream.write_all(challenge.as_bytes()).map_err(|_| {
        LiveFailure::Rejected("the bridge closed before the identity challenge".to_owned())
    })?;
    let proof_deadline = Instant::now() + LIVE_RESPONSE_TIMEOUT;
    // This read happens before any mutation is sent. Report a failure as a
    // refusal, not an unknown write, so no caller offers a retry.
    let proof = read_live_response(
        &mut stream,
        "state",
        proof_deadline,
        MAX_LIVE_RESPONSE_BYTES,
    )
    .map_err(|failure| LiveFailure::Rejected(failure.message().to_owned()))?;
    let expected = live_challenge_proof(token, &nonce);
    if proof["ok"] != true || proof["challenge"].as_str() != Some(expected.as_str()) {
        return Err(LiveFailure::Rejected(
            "the bridge did not prove it owns the session token".to_owned(),
        ));
    }

    let request = json!({
        "session_id": session,
        "token": token,
        "method": method,
        "params": params,
    });
    let mut line = serde_json::to_string(&request).unwrap_or_else(|_| "{}".to_owned());
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|_| {
        LiveFailure::Rejected("the editor bridge closed before the request was sent".to_owned())
    })?;
    // Red: a stalled bridge blocked read_line forever and stalled the MCP
    // runtime. Green: reads use a deadline and a size limit; callers run this
    // blocking transport off the runtime thread.
    let deadline = Instant::now() + LIVE_RESPONSE_TIMEOUT;
    let reply = read_live_response(&mut stream, method, deadline, MAX_LIVE_RESPONSE_BYTES)?;
    // Red: a JSON reply such as `null`, `{}`, or `{"ok":true}` was returned as
    // a normal reply, so a write that may have applied looked accepted. Green:
    // a success must carry the bridge's result and, for a mutation, a boolean
    // `changed`; anything else after a write reports an unknown outcome. Bridge
    // refusals keep their current shape.
    let ok = reply.get("ok").and_then(Value::as_bool);
    let refusal = reply
        .get("error")
        .and_then(|value| value.get("code"))
        .and_then(Value::as_str);
    if ok == Some(false) && refusal == Some("request_timeout") && is_live_write(method) {
        return Err(LiveFailure::Unknown(
            "the editor bridge did not answer the write in time".to_owned(),
        ));
    }
    if ok != Some(true) && !(ok == Some(false) && refusal.is_some()) {
        return Err(LiveFailure::Unknown(
            "the editor bridge reply was neither a success nor a refusal".to_owned(),
        ));
    }
    if ok == Some(true) {
        let result = reply.get("result");
        let confirmed = result.is_some_and(Value::is_object)
            && (!is_live_write(method)
                || result
                    .and_then(|value| value.get("changed"))
                    .is_some_and(Value::is_boolean));
        if !confirmed {
            return Err(LiveFailure::Unknown(
                "the editor bridge success reply did not confirm the edit".to_owned(),
            ));
        }
    }
    Ok(reply)
}

/// CLI result for a write whose outcome cannot be determined. A refusal is a
/// bridge decision; this is a transport or decode failure after the write was
/// sent, so the caller must check editor state before retrying.
fn live_unknown_outcome(message: String) -> Value {
    json!({
        "operation": "live",
        "ok": false,
        "error": {
            "code": "unknown_outcome",
            "message": message,
            "next_action": "Check the editor state before retrying; the write may have been applied.",
        },
        "write_may_have_applied": true,
    })
}

fn live_failure_result(method: &str, failure: LiveFailure) -> Result<Value, LiveFailure> {
    match failure {
        LiveFailure::Unknown(message) if is_live_write(method) => Ok(live_unknown_outcome(
            format!("write outcome is unknown: {message}"),
        )),
        failure => Err(failure),
    }
}

fn run_live(params: &LiveParams) -> ExitCode {
    let handshake = match fs::read_to_string(&params.handshake) {
        Ok(handshake) => handshake,
        Err(error) => return fail("live", &format!("cannot read handshake file: {error}")),
    };
    let value = match request_live(&handshake, &params.method, &params.params) {
        Ok(value) => value,
        Err(failure) => match live_failure_result(&params.method, failure) {
            Ok(value) => return emit(&value, true),
            Err(failure) => return fail("live", failure.message()),
        },
    };
    let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
    println!(
        "{}",
        serde_json::to_string(&value).unwrap_or_else(|_| value.to_string())
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn main() -> ExitCode {
    let raw: Vec<_> = std::env::args_os().collect();
    let mcp = raw
        .get(1)
        .is_some_and(|value| value.to_str() == Some("mcp"));
    let args = match collect_args(raw) {
        Ok(args) => args,
        Err(message) => {
            // MCP stdout carries only protocol messages, like other arg errors.
            if mcp {
                eprintln!("{message}");
                return ExitCode::FAILURE;
            }
            return fail("operation", &message);
        }
    };
    let parsed = match parse_args(&args) {
        Ok(parsed) => parsed,
        Err(error) => {
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) {
                print!("{error}");
                return ExitCode::SUCCESS;
            }
            if is_mcp_invocation(&args) {
                // MCP stdout carries only protocol messages. Report argument
                // errors on stderr before the transport starts.
                eprintln!("{error}");
                return ExitCode::FAILURE;
            }
            return fail("operation", &error.to_string());
        }
    };
    let agent = match Agent::new(&parsed.read_roots, &parsed.write_roots) {
        Ok(agent) => agent,
        Err(error)
            if parsed.tool.is_none() && parsed.live.is_none() && parsed.destructive.is_none() =>
        {
            // MCP stdout carries only protocol messages.
            eprintln!("invalid roots: {error}");
            return ExitCode::FAILURE;
        }
        Err(error) => return fail("operation", &format!("invalid roots: {error}")),
    };
    if let Some(live) = parsed.live.as_ref() {
        return run_live(live);
    }
    if let Some((tool, fields, allowed)) = parsed.destructive.as_ref() {
        let result = destructive::execute(
            tool,
            fields,
            *allowed,
            &parsed.read_roots,
            &parsed.write_roots,
        );
        return emit(&result, parsed.json);
    }
    if parsed.tool.is_none() {
        return match run_mcp(
            agent,
            parsed.read_roots,
            parsed.write_roots,
            parsed.allow_destructive,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{message}");
                ExitCode::FAILURE
            }
        };
    }
    match (parsed.tool, parsed.op) {
        (Some(tool), Some(op)) => match agent.run(op) {
            Ok(result) => emit(&result, parsed.json),
            Err(error) => emit(&error.to_result(tool), parsed.json),
        },
        _ => fail("operation", "operation was not parsed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Exclusive temp workspace that cleans up even when an assertion fails.
    pub(crate) struct TestWorkspace(PathBuf);

    impl TestWorkspace {
        pub(crate) fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("photrez-{label}-{}-{nanos:x}", std::process::id()));
            fs::create_dir(&path).expect("exclusive test workspace");
            Self(fs::canonicalize(&path).expect("canonical workspace"))
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn reply_server(bytes: Vec<u8>) -> (u16, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let port = listener.local_addr().expect("local address").port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept test client");
            stream.write_all(&bytes).expect("write test reply");
        });
        (port, handle)
    }

    const TEST_LIVE_TOKEN: &str = "[REDACTED:API key param]";

    // A fake bridge that proves the challenge, then answers the mutation. The
    // proof algorithm mirrors the editor bridge so the client proceeds to send
    // the request before this server writes the chosen reply.
    fn proving_reply_server(second_reply: Vec<u8>) -> (u16, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let port = listener.local_addr().expect("local address").port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept test client");
            let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
            let mut challenge = String::new();
            reader.read_line(&mut challenge).expect("read challenge");
            let frame: Value = serde_json::from_str(challenge.trim()).expect("challenge json");
            assert_eq!(frame["method"], "challenge");
            let nonce = frame["nonce"].as_str().expect("challenge nonce");
            let proof = live_challenge_proof(TEST_LIVE_TOKEN, nonce);
            writeln!(stream, "{}", json!({"ok": true, "challenge": proof}))
                .expect("write challenge reply");
            let mut request = String::new();
            let _ = reader.read_line(&mut request);
            assert!(!request.is_empty(), "client must send the request");
            stream.write_all(&second_reply).expect("write second reply");
        });
        (port, handle)
    }

    /// A proof-capable bridge that accepts `count` mutations, records each
    /// request, then closes without a reply. The client must classify the sent
    /// writes as unknown, not as rejected input.
    fn proving_lost_reply_server(count: usize) -> (u16, thread::JoinHandle<Vec<Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let port = listener.local_addr().expect("local address").port();
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..count {
                let (mut stream, _) = listener.accept().expect("accept test client");
                let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
                let mut challenge = String::new();
                reader.read_line(&mut challenge).expect("read challenge");
                let frame: Value = serde_json::from_str(challenge.trim()).expect("challenge json");
                assert_eq!(frame["method"], "challenge");
                let nonce = frame["nonce"].as_str().expect("challenge nonce");
                let proof = live_challenge_proof(TEST_LIVE_TOKEN, nonce);
                writeln!(stream, "{}", json!({"ok": true, "challenge": proof}))
                    .expect("write challenge reply");
                let mut request = String::new();
                reader.read_line(&mut request).expect("read request");
                requests.push(serde_json::from_str(request.trim()).expect("request json"));
                // Close with no reply so the client sees the lost write.
            }
            requests
        });
        (port, handle)
    }

    /// RED before fix: request_live sent session params to any listener on the
    /// handshake port. GREEN: it challenges first and sends nothing when the
    /// peer cannot prove it knows the token.
    #[test]
    fn live_call_rejects_an_unproven_peer_before_sending_params() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let port = listener.local_addr().expect("local address").port();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept test client");
            let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
            let mut challenge = String::new();
            reader.read_line(&mut challenge).expect("read challenge");
            assert_eq!(
                serde_json::from_str::<Value>(challenge.trim()).expect("challenge json")["method"],
                "challenge"
            );
            let mut stream = stream;
            writeln!(stream, "{}", json!({"ok": true, "challenge": "wrong"}))
                .expect("write forged proof");
            stream
                .set_read_timeout(Some(Duration::from_millis(200)))
                .expect("set test read timeout");
            let mut params = String::new();
            let _ = reader.read_line(&mut params);
            params
        });
        let handshake = json!({"session_id": "s", "token": "token-abc", "port": port}).to_string();
        let error = request_live(&handshake, "state", &json!({})).expect_err("peer is rejected");
        assert!(matches!(error, LiveFailure::Rejected(_)), "{error:?}");
        let params = server.join().expect("test server");
        assert!(
            params.is_empty(),
            "must not send request params to an unproven peer"
        );
    }

    /// RED before fix: a reply of `{}` parsed as JSON and was returned as a
    /// normal reply, so a sent write looked accepted. GREEN: request_live
    /// turns an unrecognised reply into Unknown; callers then report
    /// unknown_outcome with write_may_have_applied.
    #[test]
    fn live_write_with_an_unrecognised_reply_is_unknown() {
        let (port, server) = proving_reply_server(b"{}\n".to_vec());
        let handshake =
            json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
        let failure = request_live(&handshake, "select_all", &json!({}))
            .expect_err("an unrecognised reply is not a success");
        assert!(matches!(failure, LiveFailure::Unknown(_)), "{failure:?}");
        server.join().expect("test server");
    }

    /// A real bridge refusal keeps its response shape. The new reply check
    /// must not convert it into an unknown outcome.
    #[test]
    fn live_bridge_refusal_is_returned_as_a_reply() {
        let reply =
            b"{\"ok\":false,\"error\":{\"code\":\"version_conflict\",\"message\":\"stale\"}}\n";
        let (port, server) = proving_reply_server(reply.to_vec());
        let handshake =
            json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
        let value = request_live(&handshake, "select_all", &json!({}))
            .expect("a bridge refusal is a normal reply");
        assert_eq!(value["error"]["code"], "version_conflict");
        server.join().expect("test server");
    }

    /// RED before fix: `{"ok":true}` after a write was returned as a normal
    /// reply although it carried no result confirming the edit. GREEN: an
    /// incomplete success becomes Unknown, so callers report unknown_outcome.
    #[test]
    fn live_write_success_without_a_result_is_unknown() {
        let (port, server) = proving_reply_server(b"{\"ok\":true}\n".to_vec());
        let handshake =
            json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
        let failure = request_live(&handshake, "select_all", &json!({}))
            .expect_err("a success without a result is not confirmed");
        assert!(matches!(failure, LiveFailure::Unknown(_)), "{failure:?}");
        server.join().expect("test server");
    }

    /// RED before fix: a result object without `changed` was accepted for a
    /// mutation. GREEN: the bridge's edit result must include the boolean.
    #[test]
    fn live_write_success_without_changed_is_unknown() {
        let (port, server) = proving_reply_server(b"{\"ok\":true,\"result\":{}}\n".to_vec());
        let handshake =
            json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
        let failure = request_live(&handshake, "select_all", &json!({}))
            .expect_err("a mutation without changed is not confirmed");
        assert!(matches!(failure, LiveFailure::Unknown(_)), "{failure:?}");
        server.join().expect("test server");
    }

    /// A complete success still passes; the stricter check must not reject the
    /// reply shape the bridge actually publishes for a mutation.
    #[test]
    fn live_write_with_a_complete_result_is_a_reply() {
        let reply = b"{\"ok\":true,\"result\":{\"changed\":true,\"document_version\":1}}\n";
        let (port, server) = proving_reply_server(reply.to_vec());
        let handshake =
            json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
        let value = request_live(&handshake, "select_all", &json!({}))
            .expect("a confirmed mutation is a normal reply");
        assert_eq!(value["result"]["changed"], true);
        server.join().expect("test server");
    }

    /// RED before fix: `std::env::args()` panicked on a non-Unicode argument.
    /// GREEN: collection returns an error that `main` reports normally.
    #[test]
    fn non_unicode_argument_is_an_error_not_a_panic() {
        #[cfg(unix)]
        let invalid = {
            use std::os::unix::ffi::OsStringExt;
            std::ffi::OsString::from_vec(vec![0xff])
        };
        #[cfg(windows)]
        let invalid = {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0xd800])
        };
        assert!(
            collect_args(vec![invalid]).is_err(),
            "a non-Unicode argument must not panic"
        );
        let valid: Vec<_> = ["photrez-agent", "--help"]
            .into_iter()
            .map(std::ffi::OsString::from)
            .collect();
        assert_eq!(
            collect_args(valid).expect("Unicode arguments pass"),
            vec!["photrez-agent", "--help"]
        );
    }

    /// RED before fix: a failure while reading the proof was Unknown, so a
    /// write reported unknown_outcome although nothing was sent. GREEN: proof
    /// failures are Rejected; only failures after the mutation stays Unknown.
    #[test]
    fn live_proof_read_failure_is_rejected_before_any_write() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let port = listener.local_addr().expect("local address").port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept test client");
            let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
            let mut challenge = String::new();
            reader.read_line(&mut challenge).expect("read challenge");
            stream
                .write_all(b"not-json\n")
                .expect("write malformed challenge reply");
            stream
                .set_read_timeout(Some(Duration::from_millis(200)))
                .expect("set test read timeout");
            let mut request = String::new();
            let _ = reader.read_line(&mut request);
            request
        });
        let handshake =
            json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string();
        let failure = request_live(&handshake, "select_all", &json!({}))
            .expect_err("a malformed proof reply is rejected");
        assert!(matches!(failure, LiveFailure::Rejected(_)), "{failure:?}");
        let request = server.join().expect("test server");
        assert!(
            request.is_empty(),
            "no mutation request may be sent before a valid proof"
        );
    }

    /// RED proof: `is_optional_field` marked every shared field name optional,
    /// so the MCP schema advertised `entry_id` and `source` as optional although
    /// the runtime rejects requests without them. Green: only the token stays
    /// optional, preserving its dedicated confirmation_required response.
    #[test]
    fn destructive_schema_requires_operation_fields_but_not_the_token() {
        fn spec(tool: &str) -> &'static Spec {
            SPECS
                .iter()
                .find(|candidate| candidate.tool == tool)
                .expect("spec exists")
        }
        fn required(schema: &Map<String, Value>) -> Vec<&str> {
            schema["required"]
                .as_array()
                .expect("required array")
                .iter()
                .filter_map(Value::as_str)
                .collect()
        }

        let restore = schema_for(spec("restore_quarantine"));
        assert!(required(&restore).contains(&"entry_id"));

        let overwrite = schema_for(spec("overwrite_file"));
        assert!(required(&overwrite).contains(&"source"));

        for tool in ["delete_file", "overwrite_file"] {
            let schema = schema_for(spec(tool));
            assert!(!required(&schema).contains(&"confirmation_token"));
        }
    }

    #[test]
    fn f_opt_bool_defaults_only_when_the_key_is_absent() {
        // Red: an explicit null defaulted like an absent key, so a provided
        // null could reach the destructive default.
        let mut fields = Map::new();
        fields.insert("delete_cropped_pixels".to_owned(), Value::Null);
        assert!(f_opt_bool(&fields, "delete_cropped_pixels").is_err());

        // Green: absence defaults; explicit false and its CLI string stay false.
        assert_eq!(f_opt_bool(&Map::new(), "delete_cropped_pixels"), Ok(None));
        fields.insert("delete_cropped_pixels".to_owned(), json!(false));
        assert_eq!(
            f_opt_bool(&fields, "delete_cropped_pixels"),
            Ok(Some(false))
        );
        fields.insert("delete_cropped_pixels".to_owned(), json!("false"));
        assert_eq!(
            f_opt_bool(&fields, "delete_cropped_pixels"),
            Ok(Some(false))
        );
        fields.insert("delete_cropped_pixels".to_owned(), json!(true));
        assert_eq!(f_opt_bool(&fields, "delete_cropped_pixels"), Ok(Some(true)));
    }

    #[test]
    fn unknown_tool_arguments_are_rejected_before_defaults_apply() {
        // Red: the singular delete_cropped_pixel key was ignored, so the
        // crop fell back to discarding pixels the caller asked to keep.
        // Green: undeclared keys are refused by name; declared keys pass.
        let mut fields = Map::new();
        fields.insert("path".to_owned(), json!("in.ptz"));
        fields.insert("output_path".to_owned(), json!("out.ptz"));
        fields.insert("x".to_owned(), json!(0));
        fields.insert("y".to_owned(), json!(0));
        fields.insert("width".to_owned(), json!(10));
        fields.insert("height".to_owned(), json!(10));
        fields.insert("delete_cropped_pixel".to_owned(), json!(false));
        let error = reject_unknown_fields("apply_crop", &fields)
            .expect_err("the singular key is not a declared argument");
        assert!(error.contains("delete_cropped_pixel"), "{error}");
        fields.remove("delete_cropped_pixel");
        fields.insert("delete_cropped_pixels".to_owned(), json!(false));
        assert!(reject_unknown_fields("apply_crop", &fields).is_ok());
        assert!(
            reject_unknown_fields("no_such_tool", &fields).is_ok(),
            "unknown tools keep their existing dispatch error"
        );
    }

    #[test]
    fn f_opt_num_defaults_only_when_the_key_is_absent() {
        // Red: an explicit null returned the same default as an absent key.
        let mut fields = Map::new();
        fields.insert("opacity".to_owned(), Value::Null);
        assert!(f_opt_num(&fields, "opacity").is_err());
        fields.insert("opacity".to_owned(), json!("not-a-number"));
        assert!(f_opt_num(&fields, "opacity").is_err());
        fields.insert("opacity".to_owned(), json!("Infinity"));
        assert!(f_opt_num(&fields, "opacity").is_err());

        // Green: absence defaults; finite JSON numbers and numeric strings work.
        assert_eq!(f_opt_num(&Map::new(), "opacity"), Ok(None));
        fields.insert("opacity".to_owned(), json!(0.5));
        assert_eq!(f_opt_num(&fields, "opacity"), Ok(Some(0.5)));
        fields.insert("opacity".to_owned(), json!("1.25"));
        assert_eq!(f_opt_num(&fields, "opacity"), Ok(Some(1.25)));
    }

    #[test]
    fn read_live_response_holds_the_first_frame_under_the_cap() {
        let first = json!({"ok": true});
        let payload = format!("{}\n{}\n", first, json!({"ok": false}));
        let (port, server) = reply_server(payload.into_bytes());
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect test server");
        server.join().expect("reply server");

        // Red: the loop measured the whole buffer, so trailing frames pushed it
        // over the cap and every read rescanned all bytes for a newline.
        // Green: the cap is checked against the first frame and the newline is
        // remembered from the chunk that carried it.
        let limit = first.to_string().len() + 1;
        let value = read_live_response(
            &mut stream,
            "state",
            Instant::now() + Duration::from_secs(2),
            limit,
        )
        .expect("first frame");
        assert_eq!(value["ok"], true);
    }

    #[test]
    fn oversized_state_response_keeps_the_document_binding() {
        // Red: the fixture put metadata at the result root, but the producer
        // emits a first-sorting `binding` object before the pixel array. A
        // hand-written root-level fixture hid that the salvage helpers read
        // the binding copy from the truncated prefix. Green: the fixture uses
        // the producer's explicit byte order, so the helpers see the same
        // fields the bridge emits before `render_bytes`.
        let mut payload = String::from(
            "{\"ok\":true,\"result\":{\"binding\":{\"document_id\":\"doc-7\",\"document_version\":9,\"session_generation\":4},\"document_id\":\"doc-7\",\"document_version\":9,\"dirty\":false,\"layers\":[],\"selection\":[],\"dimensions\":{\"width\":1,\"height\":1},\"render_bytes\":[",
        );
        let binding_end = payload.find("},\"document_id\"").expect("binding ends");
        for key in ["document_id", "document_version", "session_generation"] {
            assert!(
                payload[..binding_end].contains(&format!("\"{key}\":")),
                "binding carries {key} before the pixel array"
            );
        }
        assert!(
            payload.find("\"render_bytes\"").unwrap() > binding_end,
            "pixel array is emitted after the binding"
        );
        payload.push_str(&"0,".repeat(400));
        payload.push_str("]}}\n");
        let (port, server) = reply_server(payload.into_bytes());
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect test server");
        server.join().expect("reply server");

        // Red: an oversized frame returned "editor bridge response is too
        // large", so the caller never saw document_id or document_version.
        // Green: metadata and a bounded preview stay readable.
        let value = read_live_response(
            &mut stream,
            "state",
            Instant::now() + Duration::from_secs(2),
            128,
        )
        .expect("bounded state frame");
        assert_eq!(value["result"]["document_id"], "doc-7");
        assert_eq!(value["result"]["document_version"], 9);
        assert_eq!(value["result"]["session_generation"], 4);
        assert_eq!(value["result"]["pixels_truncated"], true);
    }

    #[test]
    fn timed_out_write_is_unknown_not_rejected() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let port = listener.local_addr().expect("local address").port();
        let server = thread::spawn(move || {
            let (_stream, _) = listener.accept().expect("accept test client");
            thread::sleep(Duration::from_millis(400));
        });
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect test server");

        // Red: a timeout surfaced as a plain string and callers mapped it to
        // invalid_params, implying the write was refused. Green: a sent write
        // that times out is an unknown outcome.
        let result = read_live_response(
            &mut stream,
            "select_all",
            Instant::now() + Duration::from_millis(100),
            MAX_LIVE_RESPONSE_BYTES,
        );
        match result {
            Err(LiveFailure::Unknown(message)) => {
                assert!(message.contains("after the write was sent"), "{message}");
            }
            other => panic!("expected an unknown write outcome, got {other:?}"),
        }
        server.join().expect("stall server");
    }

    #[test]
    fn empty_and_incomplete_frames_are_unknown_not_rejected() {
        // RED proof: an empty frame and a truncated JSON frame both reached
        // `serde_json::from_str` and were mapped to Rejected, so a sent write
        // looked like refused input. Green: a transport or decode failure is
        // an unknown outcome.
        for payload in [Vec::new(), b"{\"ok\":true".to_vec()] {
            let (port, server) = reply_server(payload);
            let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect server");
            server.join().expect("reply server");
            let result = read_live_response(
                &mut stream,
                "select_all",
                Instant::now() + Duration::from_secs(2),
                MAX_LIVE_RESPONSE_BYTES,
            );
            match result {
                Err(LiveFailure::Unknown(_)) => {}
                other => panic!("expected an unknown outcome, got {other:?}"),
            }
        }
    }

    #[test]
    fn valid_bridge_refusal_is_not_a_transport_failure() {
        let refusal = json!({"ok": false, "error": {"code": "consent_required"}});
        let (port, server) = reply_server(format!("{refusal}\n").into_bytes());
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect server");
        server.join().expect("reply server");

        // A well-formed refusal is a bridge decision, not a transport failure.
        // It must stay a parseable value with its own error code.
        let value = read_live_response(
            &mut stream,
            "set-layer-visibility",
            Instant::now() + Duration::from_secs(2),
            MAX_LIVE_RESPONSE_BYTES,
        )
        .expect("valid refusal parses");
        assert_eq!(value["error"]["code"], "consent_required");
    }

    #[test]
    fn live_unknown_outcome_json_carries_the_risk_flag() {
        // RED proof: the failure path used `fail("live", ...)`, whose JSON had
        // error.code "invalid_input" and no write_may_have_applied flag.
        // Green: the dedicated payload reports unknown_outcome and the risk.
        let value = live_unknown_outcome("write outcome is unknown: timeout".to_owned());
        assert_eq!(value["error"]["code"], "unknown_outcome");
        assert_eq!(value["write_may_have_applied"], true);
        assert_eq!(value["ok"], false);

        // Real input failures keep fail's invalid_input code.
        let input_failure = OperationError {
            code: "invalid_input",
            message: "bad path".to_owned(),
            next_action: "Check the input and retry.",
        }
        .to_result("live");
        assert_eq!(input_failure["error"]["code"], "invalid_input");
    }

    #[test]
    fn run_live_unknown_write_keeps_nonzero_exit() {
        let (port, server) = proving_lost_reply_server(2);
        let workspace = TestWorkspace::new("live");
        let handshake = workspace.path().join("handshake.json");
        fs::write(
            &handshake,
            json!({"session_id": "s", "token": TEST_LIVE_TOKEN, "port": port}).to_string(),
        )
        .expect("handshake");
        let handshake_text = fs::read_to_string(&handshake).expect("handshake text");
        let params = LiveParams {
            handshake,
            method: "select_all".to_owned(),
            params: json!({}),
        };

        // RED proof: the listener never answered the challenge, so the client
        // rejected the call before sending `select_all`. A nonzero exit from
        // that input error passed the old test. GREEN: the peer proves the
        // token, receives the mutation, then closes without a reply.
        let failure = request_live(&handshake_text, "select_all", &json!({}))
            .expect_err("a lost reply is not a rejection");
        let value = live_failure_result("select_all", failure)
            .expect("sent write loss maps to an unknown outcome");
        assert_eq!(value["error"]["code"], "unknown_outcome");
        assert_eq!(value["write_may_have_applied"], true);

        let code = run_live(&params);
        let requests = server.join().expect("proving server");
        assert_eq!(requests.len(), 2, "both connections were proven");
        for request in &requests {
            assert_eq!(
                request["method"], "select_all",
                "the write reached the bridge"
            );
            assert_eq!(request["session_id"], "s");
        }
        assert_ne!(code, ExitCode::SUCCESS, "nonzero exit is preserved");
    }

    #[test]
    fn live_write_accepts_the_prepared_document_id() {
        // The bridge refuses writes that do not name the document from the
        // last state read. The CLI must carry that id through parse_args.
        let args: Vec<String> = [
            "photrez-agent",
            "live",
            "--handshake",
            "handshake.json",
            "--method",
            "set-layer-visibility",
            "--document-id",
            "doc-9",
            "--expected-version",
            "3",
        ]
        .iter()
        .map(|value| (*value).to_owned())
        .collect();
        let parsed = parse_args(&args).expect("parse live write");
        let live = parsed.live.expect("live params");
        assert_eq!(live.params["document_id"], "doc-9");
        assert_eq!(live.params["expected_version"], 3);
    }

    /// Red: capabilities reported `protocol` as if negotiated, and the count
    /// used every SPEC. Green: the value is labelled as supported, and the
    /// count follows the same enabled list as tools/list.
    #[test]
    fn capabilities_labels_supported_protocol_and_enabled_count() {
        let capabilities = capabilities_resource(&[], &[], false);
        assert_eq!(capabilities["supported_protocol"], "2026-07-28");
        assert!(capabilities.get("protocol").is_none());
        assert_eq!(
            capabilities["operations"],
            (enabled_specs(false).len() + 1) as u64
        );
    }

    /// RED proof: with `--allow-destructive` the catalog exposed
    /// `overwrite_file`, but capabilities claimed only `no-replace`, so a
    /// caller could not learn about the confirmed exception. Green: ordinary
    /// writes keep `no-replace` and the exception is advertised separately.
    #[test]
    fn capabilities_advertises_the_confirmed_overwrite_exception() {
        let closed = capabilities_resource(&[], &[], false);
        assert_eq!(closed["write_policy"], "no-replace");
        assert_eq!(closed["write_policy_exception"], "none");

        let open = capabilities_resource(&[], &[], true);
        assert_eq!(open["write_policy"], "no-replace");
        let exception = open["write_policy_exception"]
            .as_str()
            .expect("exception is described");
        assert!(exception.contains("overwrite_file"), "{exception}");
        assert!(exception.contains("prepare_destructive"), "{exception}");
    }

    /// Red: the catalog listed every SPEC, so it advertised tools hidden from
    /// tools/list. Green: catalog and count come from the filtered specs plus
    /// live_call that tools/list uses.
    #[test]
    fn resources_track_enabled_mcp_tools() {
        let hidden = SPECS
            .iter()
            .find(|spec| destructive::is_destructive(spec.tool))
            .expect("a destructive spec exists")
            .tool;
        let catalog = commands_resource(false);
        let tools: Vec<&str> = catalog["commands"]
            .as_array()
            .expect("command array")
            .iter()
            .filter_map(|entry| entry["tool"].as_str())
            .collect();
        assert!(!tools.contains(&hidden), "{hidden} must stay hidden");
        assert!(tools.contains(&LIVE_CALL_TOOL));
        assert_eq!(catalog["count"], (enabled_specs(false).len() + 1) as u64);

        let open = commands_resource(true);
        let open_tools: Vec<&str> = open["commands"]
            .as_array()
            .expect("command array")
            .iter()
            .filter_map(|entry| entry["tool"].as_str())
            .collect();
        assert!(open_tools.contains(&hidden));
    }

    /// Red: every parse error went through `fail`, which writes a JSON object
    /// to stdout; MCP needs stderr. Green: MCP calls are recognised so their
    /// argument errors stay off the protocol stream.
    #[test]
    fn mcp_invocation_is_recognised_from_raw_arguments() {
        let mcp: Vec<String> = ["photrez-agent", "mcp", "--read-root"]
            .iter()
            .map(|value| (*value).to_owned())
            .collect();
        let cli: Vec<String> = ["photrez-agent", "inspect-document", "--read-root"]
            .iter()
            .map(|value| (*value).to_owned())
            .collect();
        assert!(is_mcp_invocation(&mcp));
        assert!(!is_mcp_invocation(&cli));
    }

    /// Red: the inventory called fs::read_dir on the configured path, so a
    /// swapped directory could supply names and sizes. Green: the listing
    /// reads through a startup handle and keeps the extension filter.
    #[test]
    fn documents_resource_uses_the_authorized_handle() {
        let workspace = TestWorkspace::new("docs");
        let configured = workspace.path().join("configured");
        let authorized = workspace.path().join("authorized");
        fs::create_dir_all(&configured).expect("configured dir");
        fs::create_dir_all(&authorized).expect("authorized dir");
        fs::write(configured.join("decoy.ptz"), b"12345").expect("decoy document");
        fs::write(authorized.join("listed.ptz"), b"1234567890").expect("listed document");
        fs::write(authorized.join("notes.txt"), b"ignored").expect("non document");

        let dir = Dir::open_ambient_dir(&authorized, cap_std::ambient_authority())
            .expect("authorized handle");
        // The configured path and the handle deliberately differ. Only the
        // handle's entries may appear, which proves the path is not reopened.
        let value = documents_resource(
            std::slice::from_ref(&configured),
            std::slice::from_ref(&dir),
        );
        drop(dir);
        let documents = value["documents"].as_array().expect("documents");
        assert_eq!(documents.len(), 1, "only the handle's .ptz is listed");
        let expected = configured.join("listed.ptz").to_string_lossy().into_owned();
        assert_eq!(documents[0]["path"], expected.as_str());
        assert_eq!(documents[0]["bytes"], 10);
    }

    /// RED: the inventory compared `.ptz` case-sensitively, so a valid
    /// `art.PTZ` was omitted, and it listed a directory named `archive.ptz`
    /// even though reads reject nonregular entries. GREEN: the extension match
    /// ignores case and only regular files are listed.
    #[test]
    fn documents_resource_lists_regular_ptz_case_insensitively() {
        let workspace = TestWorkspace::new("docs-case");
        let root = workspace.path().join("root");
        fs::create_dir_all(root.join("archive.ptz")).expect("directory with the extension");
        fs::write(root.join("art.PTZ"), b"1234").expect("uppercase document");
        fs::write(root.join("plain.ptz"), b"123456").expect("lowercase document");

        let dir =
            Dir::open_ambient_dir(&root, cap_std::ambient_authority()).expect("authorized handle");
        let value = documents_resource(std::slice::from_ref(&root), std::slice::from_ref(&dir));
        drop(dir);

        let names: Vec<_> = value["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .map(|document| document["path"].as_str().expect("path").to_owned())
            .collect();
        assert_eq!(
            names.len(),
            2,
            "the directory and non-PTZ files are skipped"
        );
        assert!(names.iter().any(|name| name.ends_with("art.PTZ")));
        assert!(names.iter().any(|name| name.ends_with("plain.ptz")));
    }

    /// RED: a supplied non-string value was read as absent, so a malformed
    /// payload silently applied the operation default. GREEN: only an absent
    /// key defaults; a non-string value is rejected.
    #[test]
    fn optional_text_field_rejects_a_non_string_value() {
        let mut fields = Map::new();
        assert_eq!(
            f_opt_str(&fields, "align").expect("absent key defaults"),
            None
        );
        fields.insert("align".to_owned(), json!("center"));
        assert_eq!(
            f_opt_str(&fields, "align").expect("string value"),
            Some("center".to_owned())
        );
        fields.insert("align".to_owned(), json!(4));
        assert!(
            f_opt_str(&fields, "align").is_err(),
            "a non-string value must not fall back to the default"
        );
    }

    /// RED: plain output only read a top-level `changed` field, so a
    /// destructive result printed `changed=false` and hid the recovery id.
    /// GREEN: the effect name and `entry_id` from the nested result are shown.
    #[test]
    fn plain_output_reports_the_destructive_effect_and_recovery_id() {
        let value = json!({
            "ok": true,
            "operation": "delete-file",
            "result": {"deleted": true, "committed": true, "entry_id": "entry-1"},
        });
        let effect = destructive_effect(&value).expect("destructive effect");
        assert_eq!(effect.name, "deleted");
        assert_eq!(effect.recovery_id, Some("entry-1"));
        assert!(
            destructive_effect(&json!({"ok": true, "result": {"changed": true}})).is_none(),
            "a non-destructive result has no effect"
        );
    }

    /// RED: the handshake read a pathname outside the configured read root.
    /// GREEN: the root-bound reader refuses it before any bytes are returned.
    #[test]
    fn handshake_outside_the_read_root_is_refused() {
        let workspace = TestWorkspace::new("handshake-root");
        let root = workspace.path().join("root");
        fs::create_dir_all(&root).expect("read root");
        let root = fs::canonicalize(&root).expect("canonical read root");
        let inside = root.join("handshake.json");
        fs::write(&inside, br#"{"port":1}"#).expect("inside handshake");
        let outside = workspace.path().join("outside.json");
        fs::write(&outside, br#"{"port":2}"#).expect("outside handshake");
        let files = RootFileIo::new(std::slice::from_ref(&root), &[]).expect("valid roots");

        assert_eq!(
            read_handshake_under_root(&files, &inside).expect("inside handshake"),
            r#"{"port":1}"#
        );
        assert!(
            read_handshake_under_root(&files, &outside).is_err(),
            "a handshake outside the read root must be refused"
        );
    }

    /// RED: the handshake was opened by pathname before the size bound, so a
    /// FIFO substituted for it blocked the MCP request. GREEN: the root-bound
    /// reader opens non-blocking and refuses the non-regular entry at once.
    #[cfg(unix)]
    #[test]
    fn handshake_pipe_is_refused_without_blocking() {
        let workspace = TestWorkspace::new("handshake-pipe");
        let root = workspace.path().join("root");
        fs::create_dir_all(&root).expect("read root");
        let root = fs::canonicalize(&root).expect("canonical read root");
        let pipe = root.join("handshake");
        let status = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .expect("mkfifo is available");
        assert!(status.success(), "pipe was created");
        let files = RootFileIo::new(std::slice::from_ref(&root), &[]).expect("valid roots");

        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(read_handshake_under_root(&files, &pipe).is_err());
        });
        let outcome = receiver.recv_timeout(std::time::Duration::from_secs(2));
        assert!(
            outcome.is_ok(),
            "the handshake read did not block on the pipe"
        );
        assert!(outcome.expect("read returned"), "the pipe is refused");
    }

    /// RED: live_call trusted the configured pathname, so a directory replaced
    /// after startup could serve another handshake. GREEN: the read is refused
    /// when a configured root no longer names the startup directory.
    #[cfg(unix)]
    #[test]
    fn a_replaced_read_root_is_refused() {
        let workspace = TestWorkspace::new("live-root-swap");
        let root = workspace.path().join("root");
        fs::create_dir_all(&root).expect("read root");
        let startup =
            Dir::open_ambient_dir(&root, cap_std::ambient_authority()).expect("startup handle");
        assert!(root_still_names(&root, &startup));

        let moved = workspace.path().join("moved");
        fs::rename(&root, &moved).expect("root moves");
        fs::create_dir_all(&root).expect("replacement root");

        assert!(
            !root_still_names(&root, &startup),
            "a repointed root is refused"
        );
    }

    /// RED: the live subcommand had no `delete-cropped-pixels` flag, so a CLI
    /// crop always discarded outside pixels. GREEN: an explicit `false`
    /// reaches the bridge params and an omitted flag stays absent.
    #[test]
    fn live_crop_flag_reaches_the_bridge_params() {
        let args: Vec<String> = [
            "photrez-agent",
            "live",
            "--handshake",
            "handshake.json",
            "--method",
            "apply-crop",
            "--delete-cropped-pixels",
            "false",
        ]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
        let parsed = parse_args(&args).expect("valid live args");
        let live = parsed.live.expect("live params");
        assert_eq!(live.params["delete_cropped_pixels"], json!(false));

        let omitted: Vec<String> = [
            "photrez-agent",
            "live",
            "--handshake",
            "handshake.json",
            "--method",
            "apply-crop",
        ]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
        let parsed = parse_args(&omitted).expect("valid live args");
        let live = parsed.live.expect("live params");
        assert!(
            live.params.get("delete_cropped_pixels").is_none(),
            "an omitted flag must keep the bridge default"
        );
    }
}
