#[derive(Clone, Copy)]
pub(super) enum FieldKind {
    Str,
    Num,
    Bool,
    StrList,
    Json,
}

pub(super) struct Field {
    pub(super) name: &'static str,
    pub(super) kind: FieldKind,
    pub(super) desc: &'static str,
    pub(super) optional: bool,
}

pub(super) struct Spec {
    pub(super) tool: &'static str,
    pub(super) cli: &'static str,
    pub(super) about: &'static str,
    pub(super) fields: &'static [Field],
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

pub(super) static SPECS: &[Spec] = &[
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
    Spec {
        tool: "add_layer_mask",
        cli: "add-layer-mask",
        about: "Add a layer mask (reveal_all, hide_all, or grayscale PNG) and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "mode",
                kind: FieldKind::Str,
                desc: "Mask initialization mode: reveal_all (default) or hide_all",
                optional: true,
            },
            Field {
                name: "mask_image",
                kind: FieldKind::Str,
                desc: "Optional grayscale PNG mask file inside a read root",
                optional: true,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "remove_layer_mask",
        cli: "remove-layer-mask",
        about: "Remove a layer mask and write a new .ptz",
        fields: &[PATH, LAYER, OUTPUT],
    },
    Spec {
        tool: "set_layer_mask_options",
        cli: "set-layer-mask-options",
        about: "Set layer mask enabled, inverted, or linked flags and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "enabled",
                kind: FieldKind::Bool,
                desc: "Enable or disable mask evaluation",
                optional: true,
            },
            Field {
                name: "inverted",
                kind: FieldKind::Bool,
                desc: "Invert mask values",
                optional: true,
            },
            Field {
                name: "linked",
                kind: FieldKind::Bool,
                desc: "Link mask transforms with layer transforms",
                optional: true,
            },
            OUTPUT,
        ],
    },
    Spec {
        tool: "set_clipping_mask",
        cli: "set-clipping-mask",
        about: "Attach or detach a layer as a clipping mask and write a new .ptz",
        fields: &[
            PATH,
            LAYER,
            Field {
                name: "clipped",
                kind: FieldKind::Bool,
                desc: "Whether the layer is clipped to the base layer below it",
                optional: false,
            },
            OUTPUT,
        ],
    },
];
