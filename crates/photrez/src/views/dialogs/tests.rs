//! Pins the pure-logic contracts this module owns.

use super::*;

/// The About dialog's compiled-in strings: the version line is the
/// crate's own, the catalogue labels resolve, and every literal stays
/// ASCII. The embedded face covers a Latin subset and the coverage gate
/// only walks catalogue text, so a fresh codepoint in one of these
/// literals would fall through to the system font unreviewed; this test is
/// where it reddens instead.
#[test]
fn about_strings_are_ascii_and_the_version_is_the_crates() {
    assert_eq!(about_version(), concat!("v", env!("CARGO_PKG_VERSION")));

    for key in ABOUT_SPEC_LABELS {
        assert_ne!(t(key), key, "label `{key}` is not in the catalog");
        assert!(t(key).is_ascii(), "label `{key}` left the Latin subset");
    }
    for gpu_healthy in [false, true] {
        for value in about::about_spec_values(gpu_healthy) {
            assert!(!value.is_empty());
            assert!(value.is_ascii(), "value `{value}` left the Latin subset");
        }
    }
    let cpu = about::about_spec_values(false);
    let gpu = about::about_spec_values(true);
    assert_eq!(cpu[1], "CPU tile renderer");
    assert_eq!(gpu[1], "GPU (D3D11)");
    for text in [ABOUT_LINK_GITHUB, ABOUT_LINK_WEBSITE] {
        assert!(!text.is_empty());
        assert!(text.is_ascii(), "`{text}` left the Latin subset");
    }
}

/// The `Keep proportions` pill paints two colour states:
/// locked is the global border grey over an accent/10 fill with full accent
/// text, unlocked is the same grey over no fill with the dim text.
///
/// The edge is grey in both states, not accent, because one app-wide border
/// colour outranks every per-element border colour a component asks for; the
/// capture of the locked dialog measures rgb(51,51,51) on the pill's border
/// row, which is exactly [`color::BORDER`]. Fills are not affected by that
/// rule, so the accent/10 fill does paint. The 1px border is present in both
/// states, so this pins colour only - toggling the lock cannot reflow the pill.
/// RED proof: hand `resize_pill_colours` the values this function had before
/// the correction (an accent/40 edge when locked, a transparent edge when not)
/// and the locked edge, the unlocked edge and the unlocked fill assertions all
/// fail by name.
#[test]
fn resize_pill_colours_are_the_pinned_tiers() {
    let locked = resize_pill_colours(true);
    assert_eq!(
        locked.edge,
        color::BORDER,
        "the locked edge is the global border grey, not accent/40"
    );
    assert_eq!(locked.fill.a, 0.10, "the locked fill is accent/10");
    assert_eq!(locked.fill.h, color::ACCENT.h);
    assert_eq!(locked.text, color::ACCENT);

    let unlocked = resize_pill_colours(false);
    assert_eq!(
        unlocked.edge,
        color::BORDER,
        "the unlocked pill keeps the same grey edge"
    );
    assert_eq!(unlocked.fill.a, 0.0, "the unlocked pill draws no fill");
    assert_eq!(unlocked.text, color::TEXT_DIM);
}

/// The About dialog's version pill: the same ruling as the resize pill, on a
/// different surface. The component asks an accent/40 edge over an accent/10
/// fill; the edge that paints is the global border grey and the fill is
/// accent/10. The measured About capture shows rgb(51,51,51) on the pill's
/// border rows over an accent wash, which is what separates a measured edge
/// from a reading of the rule.
///
/// RED proof: hand [`about_pill_colours`] the accent/40 edge it carried before
/// this correction and the edge assertion fails by name while the fill and
/// text assertions stay green.
#[test]
fn about_pill_edge_is_the_global_grey() {
    let (edge, fill, text) = about::about_pill_colours();
    assert_eq!(
        edge,
        color::BORDER,
        "the pill's 1px edge is the global border grey, not accent/40"
    );
    assert_eq!(fill.a, 0.10, "the pill's fill keeps its own accent/10 tier");
    assert_eq!(fill.h, color::ACCENT.h);
    assert_eq!(text, color::ACCENT);
}

/// The printer cell tells a failed enumeration apart from a machine with no
/// printers, and stays silent when the list read fine.
#[test]
fn printer_notice_reports_the_failure_not_an_empty_library() {
    assert_eq!(
        print::printer_notice(Some("EnumPrintersW failed"), 0).as_deref(),
        Some("EnumPrintersW failed"),
        "the reason a refresh failed outranks the generic copy, even when no printers are listed"
    );
    assert_eq!(
        print::printer_notice(Some("offline"), 2).as_deref(),
        Some("offline"),
        "a failure is still reported even when printers are listed"
    );
    assert_eq!(
        print::printer_notice(None, 0).as_deref(),
        Some(t("dialogs.print.noPrinters").as_str()),
        "an empty list says there is nothing to print to"
    );
}

/// The print-quality badge reports the resolution the layout really lands at,
/// and changes tier with it, so a stretched print stops calling itself optimal.
#[test]
fn print_quality_badge_follows_the_measured_resolution() {
    assert_eq!(
        print::effective_ppi((2480.0, 3508.0), (210.0, 297.0)),
        300,
        "an A4 page at 2480x3508 px is the 300 PPI reference print"
    );
    assert_eq!(
        print::effective_ppi((2480.0, 3508.0), (297.0, 420.0)),
        212,
        "the same document stretched to A3 loses resolution"
    );
    assert_eq!(
        print::effective_ppi((1000.0, 1000.0), (500.0, 500.0)),
        51,
        "the worse axis decides, so a square print reads low"
    );
    assert_eq!(
        print::effective_ppi((1000.0, 1000.0), (0.0, 297.0)),
        0,
        "an unknown printed size is no resolution, not an infinite one"
    );

    assert_eq!(
        print::ppi_quality(300).0,
        "Optimal (300+ PPI)",
        "the tier boundary is inclusive at 300"
    );
    assert_eq!(print::ppi_quality(299).0, "Acceptable (150-299 PPI)");
    assert_eq!(print::ppi_quality(150).0, "Acceptable (150-299 PPI)");
    assert_eq!(
        print::ppi_quality(149).0,
        "Low resolution (min 150 PPI recommended)",
        "the tier boundary is exclusive below 150"
    );
    assert_eq!(
        crate::tokens::hsla_to_rgb(print::ppi_quality(300).2),
        (0, 44, 34)
    );
    assert_eq!(
        crate::tokens::hsla_to_rgb(print::ppi_quality(200).2),
        (69, 26, 3)
    );
    assert_eq!(
        crate::tokens::hsla_to_rgb(print::ppi_quality(100).2),
        (76, 5, 25)
    );
    assert_eq!(
        crate::tokens::hsla_to_rgb(print::ppi_quality(200).1),
        (251, 191, 36)
    );
}
