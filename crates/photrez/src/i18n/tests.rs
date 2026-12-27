use super::catalog_snapshot::load;
use super::*;

/// The 0.1.0 release shipped one catalog per locale. The reference copies
/// live under tests/fixtures/i18n, beside the other test fixtures.
fn reference_path(code: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/i18n")
        .join(code)
        .join("translation.json")
}

/// Every leaf path in a nested catalog, joined with `.`.
fn leaf_paths(
    value: &serde_json::Value,
    prefix: &str,
    out: &mut std::collections::BTreeMap<String, String>,
) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, item) in map {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                leaf_paths(item, &path, out);
            }
        }
        serde_json::Value::String(s) => {
            out.insert(prefix.to_owned(), s.clone());
        }
        _ => {}
    }
}

/// Reference fixtures keep `{{name}}` placeholders; rust-i18n YAML uses `%{name}`.
fn rust_i18n_placeholder_form(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 2..];
        let Some(close) = after_open.find("}}") else {
            out.push_str(&rest[open..]);
            return out;
        };
        let name = after_open[..close].trim();
        out.push_str("%{");
        out.push_str(name);
        out.push('}');
        rest = &after_open[close + 2..];
    }
    out.push_str(rest);
    out
}

fn reference_leaves(code: &str) -> std::collections::BTreeMap<String, String> {
    let text =
        std::fs::read_to_string(reference_path(code)).expect("the fixture catalog is in the tree");
    let value: serde_json::Value = serde_json::from_str(&text).expect("the fixture catalog parses");
    let mut out = std::collections::BTreeMap::new();
    leaf_paths(&value, "", &mut out);
    out
}

/// The catalog is the fixture copy plus the deltas that copy cannot express,
/// and nothing else. A byte copy is impossible: the release reached three
/// align strings only through inline defaults, kept the text tool's
/// commit/newline leaves under a `tools.text` object where the native catalog
/// needs a `tools.text` label, and one dead menu string in the fixture is not
/// wanted here. The native catalog also carries the keys the release never
/// had, such as the crop guide rows. Each of those is a named row below, so a
/// new divergence still fails the test instead of being absorbed by a re-copy.
#[test]
fn catalog_matches_reference_plus_named_deltas() {
    const NATIVE_ONLY: &[&str] = &[
        "adjustments.noPixels",
        // The native catalog carries the keys the release never had: the crop
        // guide and angle rows, and the loading overlay hint.
        "common.height",
        "common.loadingHint",
        "crop.angle",
        "crop.guidesDiagonal",
        "crop.guidesGolden",
        "crop.guidesGrid",
        "crop.guidesNone",
        "crop.guidesThirds",
        // The agent live-access consent prompt is native-only.
        "dialogs.agentConsent.allowRead",
        "dialogs.agentConsent.allowWrite",
        "dialogs.agentConsent.deny",
        "dialogs.agentConsent.expired",
        "dialogs.agentConsent.granted",
        "dialogs.agentConsent.renewAccess",
        "dialogs.agentConsent.request",
        "dialogs.agentConsent.revoke",
        "dialogs.agentConsent.scope",
        "dialogs.agentConsent.title",
        "dialogs.export.noDocument",
        "dialogs.paintAdjustment.applyAndPaint",
        "dialogs.paintAdjustment.message",
        "dialogs.paintAdjustment.paintAsIs",
        "dialogs.paintAdjustment.title",
        // The release hardcoded both of these in the inspector instead of
        // putting them in its catalog. The native Paper Size row reads them,
        // because it answers what the driver reported rather than asserting the
        // chosen paper is missing.
        "dialogs.print.paperListUnavailable",
        "dialogs.print.printerOffers",
        "dialogs.print.showPaperWhite",
        "dialogs.rasterizePrompt.messageShape",
        "dialogs.rasterizePrompt.messageText",
        "dialogs.rasterizePrompt.rasterize",
        "dialogs.rasterizePrompt.titleShape",
        "dialogs.rasterizePrompt.titleText",
        // The release shipped no startup recovery prompt, so these labels are native-only.
        "dialogs.recovery.alreadyOpen",
        "dialogs.recovery.decline",
        "dialogs.recovery.description",
        "dialogs.recovery.restore",
        "dialogs.recovery.title",
        "fontPicker.allFonts",
        "fontPicker.favorites",
        "fontPicker.recent",
        "locale.name",
        "menus.items.flipHorizontal",
        "menus.items.flipVertical",
        "menus.items.openTabs",
        "menus.items.rasterizeLayer",
        "menus.items.rotate180",
        "menus.items.rotate90Ccw",
        "menus.items.rotate90Cw",
        // The release spelled these three through an inline default call; here
        // they are real entries so the label resolves without a fallback.
        "properties.alignCenter",
        "properties.alignLeft",
        "properties.alignRight",
        // The Performance settings section is native-only.
        "settings.autosave",
        "settings.autosave1Min",
        "settings.autosave3Min",
        "settings.autosave5Min",
        "settings.autosaveOff",
        "settings.clearCache",
        "settings.historyStates",
        "settings.memoryAuto",
        "settings.memoryLimit",
        "settings.memoryUsage",
        "settings.performance",
        "settings.viewportAuto",
        "settings.viewportCpu",
        "settings.viewportRenderer",
        "status.fillOutsideSelection",
        "tools.options.fillGradient",
        "tools.options.fillNone",
        "tools.options.fillSolid",
        "tools.options.noMatchingFonts",
        "tools.options.none",
        "tools.options.shapeFillColor",
        "tools.options.shapeStrokeColor",
        "tools.options.strokeColor",
        // In the fixture `tools.text` is an object, so it has no leaf for the
        // tool's own name; the two action strings move to `tools.textActions`.
        "tools.text",
        "tools.textActions.commit",
        "tools.textActions.newline",
    ];
    const REFERENCE_ONLY: &[&str] = &["tools.text.commit", "tools.text.newline"];
    // Shared keys whose native English text intentionally diverges from v0.1.0.
    const TEXT_DELTAS: &[(&str, &str)] = &[
        (
            "dialogs.about.tagline",
            "Native desktop image studio. Lean. Offline. Under 80 MB.",
        ),
        (
            "dialogs.export.formats.webpDesc",
            "Lossless WebP. Compact files with full transparency support.",
        ),
        ("tools.brush", "Brush"),
        ("tools.crop", "Crop"),
        ("tools.eraser", "Eraser"),
        ("tools.eyedropper", "Eyedropper"),
        ("tools.move", "Move"),
        ("tools.shape", "Shape"),
        ("tools.text", "Text"),
    ];

    let locale = Locale::En;
    let native = load(locale).entries;
    let reference = reference_leaves(locale.code());
    let native_only: Vec<_> = native
        .keys()
        .filter(|key| !reference.contains_key(*key))
        .cloned()
        .collect();
    let reference_only: Vec<_> = reference
        .keys()
        .filter(|key| !native.contains_key(*key))
        .cloned()
        .collect();
    assert_eq!(
        native_only,
        NATIVE_ONLY,
        "{}: unrecorded keys exist only in the native catalog",
        locale.code()
    );
    assert_eq!(
        reference_only,
        REFERENCE_ONLY,
        "{}: unrecorded keys are missing from the native catalog",
        locale.code()
    );
    let renamed = [
        ("tools.text.commit", "tools.textActions.commit"),
        ("tools.text.newline", "tools.textActions.newline"),
    ];
    for (from, to) in renamed {
        assert_eq!(
            reference[from],
            native[to],
            "{}: {to} must carry the fixture text of {from}",
            locale.code()
        );
    }
    for (key, value) in &reference {
        if REFERENCE_ONLY.contains(&key.as_str()) {
            continue;
        }
        if let Some((_, en_text)) = TEXT_DELTAS.iter().find(|(delta_key, _)| delta_key == key) {
            assert_eq!(
                native.get(key).map(String::as_str),
                Some(*en_text),
                "{}: {key} is a named copy divergence and must keep its recorded text",
                locale.code()
            );
            continue;
        }
        assert_eq!(
            native.get(key).map(String::as_str),
            Some(rust_i18n_placeholder_form(value).as_str()),
            "{}: shared key {key} diverges from the fixture text",
            locale.code()
        );
    }
}

/// A lookup the catalog cannot answer renders its key on screen, and no
/// capture shows that is intentional. Every literal key the views ask for must
/// resolve in every embedded catalog.
#[test]
fn every_literal_lookup_resolves() {
    let catalogs: Vec<_> = crate::i18n::locales()
        .iter()
        .copied()
        .map(|locale| (locale, load(locale)))
        .collect();
    let mut unresolved = Vec::new();
    for path in source_files(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .as_path(),
    ) {
        let text = std::fs::read_to_string(&path).expect("a source file reads");
        let production = text.split("#[cfg(test)]").next().unwrap_or_default();
        for key in literal_lookup_keys(production) {
            for (locale, catalog) in &catalogs {
                if !catalog.entries.contains_key(&key) {
                    unresolved.push(format!(
                        "{}:{}: {key} missing from {}",
                        path.display(),
                        line_of(production, &key),
                        locale.code()
                    ));
                }
            }
        }
    }
    assert!(
        unresolved.is_empty(),
        "unresolved lookups:\n{}",
        unresolved.join("\n")
    );
}

/// `t("k")`, `t_args("k", ..)` and `t_plural("k", ..)` literals; a plural
/// lookup is expanded to the two variant keys the catalog actually stores.
fn literal_lookup_keys(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if (bytes[i] & 0b1100_0000) == 0b1000_0000 {
            i += 1;
            continue; // never cut a multi-byte character in half
        }
        let boundary =
            i == 0 || !matches!(bytes[i - 1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_');
        let (name, is_plural) = if boundary && text[i..].starts_with("t_plural(") {
            ("t_plural(", true)
        } else if boundary && text[i..].starts_with("t_args(") {
            ("t_args(", false)
        } else if boundary && text[i..].starts_with("t(") {
            ("t(", false)
        } else {
            i += 1;
            continue;
        };
        let mut j = i + name.len();
        while j < bytes.len() && matches!(bytes[j], b' ' | b'\r' | b'\n' | b'\t') {
            j += 1;
        }
        if bytes.get(j) == Some(&b'"')
            && let Some(end) = text[j + 1..].find('"')
        {
            let key = text[j + 1..j + 1 + end].to_owned();
            if is_plural {
                keys.push(format!("{key}_one"));
                keys.push(format!("{key}_other"));
            } else {
                keys.push(key);
            }
        }
        i = j;
    }
    keys.sort();
    keys.dedup();
    keys
}

/// The 1-based line a key is first asked for, for the failure message only.
fn line_of(text: &str, key: &str) -> usize {
    text.match_indices(&format!("\"{key}\""))
        .map(|(at, _)| text[..at].matches('\n').count() + 1)
        .next()
        .unwrap_or(0)
}

fn source_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(source_files(&path));
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let parent = path
                .parent()
                .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_owned));
            // The fixture catalogs and the release copies are data, not lookups.
            if name != "tests.rs" && parent.as_deref() != Some("tests") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// `{{name}}` tokens as they appear in a value, in order.
fn tokens(value: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = value;
    while let Some(open) = rest.find("%{") {
        let after_open = &rest[open + 2..];
        let Some(close) = after_open.find('}') else {
            break;
        };
        found.push(after_open[..close].trim().to_owned());
        rest = &after_open[close + 1..];
    }
    found
}

/// `{{name}}` tokens as a sorted, deduplicated set.
fn token_set(value: &str) -> Vec<String> {
    let mut set = tokens(value);
    set.sort();
    set.dedup();
    set
}

/// Every key in one locale exists in each other locale. A missing translation renders
/// as the English text, which reads as a finished translation, so only the
/// catalog itself can show the hole.
#[test]
fn locale_key_sets_match() {
    let en = load(Locale::En);
    for locale in crate::i18n::locales()
        .iter()
        .copied()
        .filter(|locale| *locale != Locale::En)
    {
        let catalog = load(locale);
        let missing_in: Vec<_> = en
            .entries
            .keys()
            .filter(|key| !catalog.entries.contains_key(*key))
            .collect();
        let extra_in: Vec<_> = catalog
            .entries
            .keys()
            .filter(|key| !en.entries.contains_key(*key))
            .collect();
        assert!(
            missing_in.is_empty() && extra_in.is_empty(),
            "{} is missing {missing_in:?}; {} has extra {extra_in:?}",
            locale.code(),
            locale.code()
        );
    }
}

/// The Settings list and the shipped catalogs must name the same locales: a
/// catalog without a list entry is unreachable, and a list entry without a
/// catalog renders the locale's own key.
#[test]
fn the_settings_list_names_every_catalog() {
    let mut catalog: Vec<String> = crate::_rust_i18n_backend()
        .available_locales()
        .iter()
        .map(|locale| locale.to_string())
        .collect();
    catalog.sort();
    let mut listed: Vec<String> = crate::i18n::locales()
        .iter()
        .map(|locale| locale.code().to_owned())
        .collect();
    listed.sort();
    assert_eq!(catalog, listed);
    for locale in crate::i18n::locales() {
        let name = load(*locale).entries["locale.name"].clone();
        assert!(
            !name.trim().is_empty(),
            "{} has no locale name",
            locale.code()
        );
        assert_eq!(
            locale.name(),
            name,
            "{} uses its catalog name",
            locale.code()
        );
    }
}

/// An empty translation renders as an empty label, which no capture shows as
/// a translation bug.
#[test]
fn no_translation_is_empty() {
    for locale in crate::i18n::locales().iter().copied() {
        let empty: Vec<_> = load(locale)
            .entries
            .iter()
            .filter(|(_, value)| value.trim().is_empty())
            .map(|(key, _)| key.clone())
            .collect();
        assert!(
            empty.is_empty(),
            "{} has empty values: {empty:?}",
            locale.code()
        );
    }
}

/// Loading IS the leaf check: [`flatten`] rejects empty and non-string
/// leaves, so this passing means neither catalog has any.

#[test]
fn leaf_counts_are_pinned() {
    for locale in crate::i18n::locales().iter().copied() {
        assert_eq!(
            load(locale).entries.len(),
            531,
            "{} leaf count",
            locale.code()
        );
    }
}

/// The placeholder inventory is the engine's whole workload, and every
/// key must name the same tokens in every locale: a translation that
/// drops `%{count}` renders a plural silently wrong.
#[test]
fn placeholder_sets_match_across_locales() {
    let en = load(Locale::En);
    let others: Vec<_> = crate::i18n::locales()
        .iter()
        .copied()
        .filter(|locale| *locale != Locale::En)
        .map(load)
        .collect();
    let all: std::collections::BTreeSet<String> = en
        .entries
        .values()
        .flat_map(|value| tokens(value))
        .collect();
    let expected: std::collections::BTreeSet<String> = ["angle", "count", "distance", "name"]
        .map(str::to_owned)
        .into_iter()
        .collect();
    assert_eq!(
        all, expected,
        "the placeholder inventory changed; the renderer must learn the new token"
    );
    for locale in &others {
        for (key, en_value) in &en.entries {
            let Some(value) = locale.entries.get(key) else {
                continue; // the key-set comparison owns missing keys
            };
            assert_eq!(
                token_set(en_value),
                token_set(value),
                "placeholder mismatch on {key}"
            );
        }
    }
}

#[test]
fn interpolation_renders_placeholders() {
    let template = "%{count} layers";
    let out = rust_i18n::replace_patterns(template, &["count"], &["3".to_string()]);
    assert_eq!(out, "3 layers");
}

/// The one locale-switching test: locale-dependent lookup assertions
/// live here or in [`plural_selection_is_real`], both serialised on
/// `super::TEST_LOCALE_LOCK`, because the harness runs tests on several threads and
/// `set_locale` is process-wide.
#[test]
fn active_locale_switches_text() {
    let _guard = super::TEST_LOCALE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous = locale();
    let en = load(Locale::En);
    let id = load(Locale::Id);
    let differing = en
        .entries
        .iter()
        .find(|(key, value)| {
            id.entries
                .get(*key)
                .is_some_and(|id_value| id_value != *value)
        })
        .map(|(key, _)| key.clone())
        .expect("the catalogs differ somewhere");

    set_locale(Locale::En);
    assert_eq!(t(&differing), en.entries[&differing]);

    set_locale(Locale::Id);
    assert_eq!(t(&differing), id.entries[&differing]);

    set_locale(previous);
}

/// `count` selects the variant through real keys: `en` distinguishes
/// 1-vs-many, `id` ships identical text for both variants on purpose
/// (correct for Indonesian) and keeps both keys rather than collapsing
/// to one.
#[test]
fn plural_selection_is_real() {
    let _guard = super::TEST_LOCALE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous = locale();
    let en = load(Locale::En);
    let id = load(Locale::Id);
    assert_ne!(
        en.entries["status.layers_one"], en.entries["status.layers_other"],
        "en must keep a real 1-vs-many distinction"
    );
    assert_eq!(
        id.entries["status.layers_one"], id.entries["status.layers_other"],
        "id ships the same text for both variants; the keys stay explicit"
    );

    set_locale(Locale::En);
    let one = t_plural("status.layers", 1);
    let many = t_plural("status.layers", 2);
    assert_eq!(
        one,
        en.entries["status.layers_one"].replace("%{count}", "1")
    );
    assert_eq!(
        many,
        en.entries["status.layers_other"].replace("%{count}", "2")
    );
    assert_eq!(
        t_plural("status.layers", 0),
        en.entries["status.layers_other"].replace("%{count}", "0")
    );
    assert_ne!(
        one, many,
        "count=1 and count=2 must render differently in en"
    );

    set_locale(Locale::Id);
    let one = t_plural("status.layers", 1);
    let many = t_plural("status.layers", 2);
    assert_eq!(
        one,
        id.entries["status.layers_one"].replace("%{count}", "1")
    );
    assert_eq!(
        many,
        id.entries["status.layers_other"].replace("%{count}", "2")
    );
    assert_ne!(
        one, many,
        "the interpolated count differs even though the templates match"
    );

    set_locale(previous);
}

/// Missing keys and wrong arguments come back as the key, never as a
/// panic. The outcome is locale-independent, so this test is safe beside
/// the one that switches locales.
#[test]
fn lookup_failures_degrade_to_the_key() {
    assert_eq!(t("no.such.key"), "no.such.key");
    // `status.layers_other` names %{count} in both locales
    assert_eq!(t_args("status.layers_other", &[]), "status.layers_other");
    assert_eq!(t_args("no.such.key", &[("count", "1")]), "no.such.key");
}

#[test]
fn locale_normalisation_degrades_to_english() {
    assert_eq!(Locale::normalize("id"), Locale::Id);
    assert_eq!(Locale::normalize("id-ID"), Locale::Id);
    assert_eq!(Locale::normalize("ID"), Locale::Id);
    assert_eq!(Locale::normalize("id_ID.UTF-8"), Locale::Id);
    assert_eq!(Locale::normalize("en"), Locale::En);
    assert_eq!(Locale::normalize("en-US"), Locale::En);
    assert_eq!(Locale::normalize("fr-FR"), Locale::Catalog("fr"));
    assert_eq!(Locale::normalize("pt-BR"), Locale::Catalog("pt-BR"));
    assert_eq!(Locale::normalize("pt_BR.UTF-8"), Locale::Catalog("pt-BR"));
    assert_eq!(Locale::normalize("zh-CN"), Locale::Catalog("zh-CN"));
    assert_eq!(Locale::normalize("zh_CN.UTF-8"), Locale::Catalog("zh-CN"));
    assert_eq!(Locale::normalize("xx-XX"), Locale::En);
    assert_eq!(Locale::normalize(""), Locale::En);
    for locale in crate::i18n::locales() {
        assert_eq!(Locale::normalize(locale.code()), *locale);
    }
}

#[test]
fn locale_normalization_falls_back_by_unique_primary_subtag() {
    for tag in ["zh", "zh-Hans", "zh-Hans-CN", "zh-SG", "zh_SG.UTF-8"] {
        assert_eq!(
            Locale::normalize(tag),
            Locale::Catalog("zh-CN"),
            "{tag} should resolve to sole zh catalog"
        );
    }
    for tag in ["pt", "pt-PT", "pt_PT.UTF-8"] {
        assert_eq!(
            Locale::normalize(tag),
            Locale::Catalog("pt-BR"),
            "{tag} should resolve to sole pt catalog"
        );
    }
}

#[test]
fn windows_locale_tag_drops_the_terminator() {
    let mut buffer: Vec<u16> = "id-ID".encode_utf16().collect();
    buffer.push(0);
    assert_eq!(decode_windows_locale_tag(&buffer), "id-ID");
}

#[test]
fn detection_order_is_env_then_stored_then_os_then_english() {
    assert_eq!(
        detect_locale(None, Some("id".to_owned()), "en-US"),
        Locale::Id
    );
    assert_eq!(
        detect_locale(None, Some("id-ID".to_owned()), "en"),
        Locale::Id
    );
    assert_eq!(detect_locale(None, None, "id_ID.UTF-8"), Locale::Id);
    assert_eq!(
        detect_locale(None, Some("  ".to_owned()), "id_ID.UTF-8"),
        Locale::Id
    );
    assert_eq!(detect_locale(None, None, ""), Locale::En);
    assert_eq!(
        detect_locale(None, Some("xx".to_owned()), "id_ID"),
        Locale::En
    );
}

/// The environment pin outranks everything else: a machine with a
/// stored `id` preference and an `id` OS tag still resolves `en` under
/// `PHOTREZ_LOCALE=en`; a blank value falls through untouched.
#[test]
fn env_override_outranks_stored_and_os() {
    assert_eq!(
        detect_locale(Some("en"), Some("id".to_owned()), "id_ID.UTF-8"),
        Locale::En
    );
    assert_eq!(
        detect_locale(Some("id"), Some("en".to_owned()), "en-US"),
        Locale::Id
    );
    assert_eq!(
        detect_locale(Some("  "), Some("id".to_owned()), "en"),
        Locale::Id
    );
    assert_eq!(
        detect_locale(Some("xx"), Some("en".to_owned()), "en"),
        Locale::En
    );
}

/// A stored preference survives a reload, through the same store the
/// startup detection reads.
#[test]
fn locale_round_trip_through_settings() {
    let dir = std::env::temp_dir().join(format!("photrez-i18n-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("settings.json");

    let store = crate::services::settings::FileSettings::at(&path);
    store.write(LOCALE_KEY, Locale::Id.code());
    let reloaded = crate::services::settings::FileSettings::at(&path);
    assert_eq!(
        initial_locale(Some(&reloaded as &dyn SettingsStore)),
        Locale::Id
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Code points used by the 12 Latin catalogs that `inter-latin.ttf` omits; covered by OS fallbacks (Segoe UI / Helvetica / Noto Sans).
const FALLBACK_RENDERED: &[char] = &[
    '\u{00A1}', // inverted exclamation mark (es)
    '\u{00B0}', // degree sign - rotation labels and tooltips
    '\u{00BF}', // inverted question mark (es)
    '\u{00C0}', // À (fr)
    '\u{00C1}', // Á (es, pt-BR)
    '\u{00C2}', // Â (pt-BR)
    '\u{00C9}', // É (fr)
    '\u{00D6}', // Ö (de)
    '\u{00D7}', // multiplication sign × (bjn, min, nij)
    '\u{00DC}', // Ü (de)
    '\u{00DF}', // ß (de)
    '\u{00E0}', // à (fr, pt-BR)
    '\u{00E1}', // á (es, pt-BR)
    '\u{00E2}', // â (pt-BR)
    '\u{00E3}', // ã (pt-BR)
    '\u{00E4}', // ä (de)
    '\u{00E7}', // ç (fr, pt-BR)
    '\u{00E8}', // è (fr)
    '\u{00E9}', // é (es, fr, pt-BR)
    '\u{00EA}', // ê (fr, pt-BR)
    '\u{00ED}', // í (es, pt-BR)
    '\u{00F1}', // ñ (es)
    '\u{00F3}', // ó (es, pt-BR)
    '\u{00F4}', // ô (fr)
    '\u{00F5}', // õ (pt-BR)
    '\u{00F6}', // ö (de)
    '\u{00F9}', // ù (fr)
    '\u{00FA}', // ú (es, pt-BR)
    '\u{00FC}', // ü (de)
    '\u{0153}', // œ (fr)
    '\u{2014}', // em dash
    '\u{2026}', // horizontal ellipsis - menu labels
    '\u{2192}', // rightwards arrow - the foreground/background swatch label
    '\u{2194}', // left-right arrow
];

/// Every non-ASCII code point in all 12 Latin catalogs must exist in `crate::INTER` or `FALLBACK_RENDERED`.
#[test]
fn latin_locales_glyph_coverage() {
    const LATIN_LOCALES: &[&str] = &[
        "en", "id", "de", "es", "fr", "pt-BR", "ban", "bjn", "jv", "min", "nij", "su",
    ];
    let face = ttf_parser::Face::parse(crate::INTER, 0).expect("the embedded face parses");
    let mut unreviewed: Vec<String> = Vec::new();
    let mut corpus = std::collections::BTreeSet::new();

    for code in LATIN_LOCALES {
        let catalog = load(Locale::normalize(code));
        let mut missing_for_locale = std::collections::BTreeSet::new();
        for text in catalog.entries.values() {
            for ch in text.chars() {
                if !ch.is_ascii() {
                    corpus.insert(ch);
                    if face.glyph_index(ch).is_none() && !FALLBACK_RENDERED.contains(&ch) {
                        missing_for_locale.insert(ch);
                    }
                }
            }
        }
        if !missing_for_locale.is_empty() {
            let chars = missing_for_locale
                .iter()
                .map(|c| format!("U+{:04X} {c:?}", *c as u32))
                .collect::<Vec<_>>()
                .join(", ");
            unreviewed.push(format!("{code}: {chars}"));
        }
    }

    assert!(!corpus.is_empty(), "Latin catalogs carry non-ASCII glyphs");
    assert!(
        unreviewed.is_empty(),
        "neither in the registered face nor reviewed fallbacks:\n{}",
        unreviewed.join("\n")
    );
    let in_face = corpus
        .iter()
        .filter(|c| face.glyph_index(**c).is_some())
        .count();
    eprintln!(
        "glyph coverage (12 Latin locales): {} code point(s) - {in_face} in the face, {} fallback-reviewed",
        corpus.len(),
        corpus.len() - in_face
    );
}

#[test]
fn settings_locale_order_puts_english_and_indonesian_before_regional() {
    let codes: Vec<&str> = crate::i18n::locales()
        .iter()
        .map(|locale| locale.code())
        .collect();
    let mut expected = codes.clone();
    expected.sort_by_key(|code| locale_sort_key(code));
    assert_eq!(codes, expected);
    let en = codes.iter().position(|code| *code == "en").unwrap();
    let id = codes.iter().position(|code| *code == "id").unwrap();
    let bjn = codes.iter().position(|code| *code == "bjn").unwrap();
    assert!(en < id && id < bjn, "unexpected locale order: {codes:?}");
}

#[test]
fn structured_locale_sort_groups_english_indonesian_international_then_regional() {
    let mut codes = vec![
        "su", "zh-CN", "ban", "pt-BR", "id", "min", "fr", "en", "ko", "bjn", "de", "nij", "ja",
        "es", "jv",
    ];
    codes.sort_by_key(|code| locale_sort_key(code));
    assert_eq!(
        codes,
        vec![
            "en", "id", "de", "es", "fr", "ja", "ko", "pt-BR", "zh-CN", "ban", "bjn", "jv", "min",
            "nij", "su",
        ]
    );
}

#[test]
fn cjk_font_fallbacks_distinguish_chinese_japanese_and_korean() {
    assert_eq!(
        font_fallbacks_for_code("zh-CN"),
        Some(&["Microsoft YaHei UI", "PingFang SC", "Noto Sans CJK SC"][..])
    );
    assert_eq!(
        font_fallbacks_for_code("zh_CN.UTF-8"),
        Some(&["Microsoft YaHei UI", "PingFang SC", "Noto Sans CJK SC"][..])
    );
    assert_eq!(
        font_fallbacks_for_code("ja"),
        Some(&["Yu Gothic UI", "Hiragino Sans", "Noto Sans CJK JP"][..])
    );
    assert_eq!(
        font_fallbacks_for_code("ko"),
        Some(&["Malgun Gothic", "Apple SD Gothic Neo", "Noto Sans CJK KR"][..])
    );
    for latin_code in [
        "en", "id", "bjn", "ban", "jv", "min", "nij", "su", "de", "es", "fr", "pt-BR",
    ] {
        assert_eq!(font_fallbacks_for_code(latin_code), None);
    }
}
