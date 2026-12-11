use std::path::{Path, PathBuf};

use cap_std::fs::Dir;
use serde_json::{Value, json};

use crate::destructive;
use crate::schema::{
    LIVE_CALL_ABOUT, LIVE_CALL_FIELDS, LIVE_CALL_TOOL, LIVE_METHODS, live_call_schema, schema_for,
};
use crate::spec::{SPECS, Spec};
pub(super) const DOCUMENTS_URI: &str = "photrez://documents";
pub(super) const COMMANDS_URI: &str = "photrez://commands";
pub(super) const CAPABILITIES_URI: &str = "photrez://capabilities";
pub(super) const ROOTS_URI: &str = "photrez://roots";

/// Enumerate through handles opened once at startup. A pathname swap after
/// startup cannot redirect this listing to another directory.
///
/// The reported path joins the configured root with the entry name. If a root
/// path is replaced after startup, the listing still comes from the startup
/// handle while that path resolves to the replacement. Reads re-canonicalize
/// the path and must stay at or below a configured root, so a swap can mislabel
/// an authorized file but cannot reach outside the roots.
pub(super) fn documents_resource(read_roots: &[PathBuf], read_dirs: &[Dir]) -> Value {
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
pub(super) fn enabled_specs(allow_destructive: bool) -> Vec<&'static Spec> {
    SPECS
        .iter()
        .filter(|spec| allow_destructive || !destructive::is_destructive(spec.tool))
        .collect()
}

pub(super) fn commands_resource(allow_destructive: bool) -> Value {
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

pub(super) fn capabilities_resource(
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

pub(super) fn roots_resource(read_roots: &[PathBuf], write_roots: &[PathBuf]) -> Value {
    json!({"read": read_roots, "write": write_roots})
}
