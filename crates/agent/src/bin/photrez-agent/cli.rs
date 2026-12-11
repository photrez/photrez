use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, Command};
use photrez_agent::agent::Operation;
use serde_json::{Map, Value, json};

use crate::destructive;
use crate::fields::{fields_from_matches, operation_from_fields};
use crate::spec::{Field, FieldKind, SPECS};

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
pub(super) fn cli() -> Command {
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
pub(super) struct LiveParams {
    pub(super) handshake: PathBuf,
    pub(super) method: String,
    pub(super) params: Value,
}

pub(super) struct Parsed {
    pub(super) tool: Option<&'static str>,
    pub(super) json: bool,
    pub(super) op: Option<Operation>,
    pub(super) live: Option<LiveParams>,
    pub(super) destructive: Option<(String, Map<String, Value>, bool)>,
    pub(super) allow_destructive: bool,
    pub(super) read_roots: Vec<PathBuf>,
    pub(super) write_roots: Vec<PathBuf>,
}

fn roots(matches: &ArgMatches, name: &str) -> Vec<PathBuf> {
    matches
        .get_many::<String>(name)
        .map(|values| values.map(PathBuf::from).collect())
        .unwrap_or_default()
}

pub(super) fn parse_args(args: &[String]) -> Result<Parsed, clap::Error> {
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
