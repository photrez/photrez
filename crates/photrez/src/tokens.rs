//! Design tokens for the native Photrez shell.
//! GPUI paints `Hsla` only, so each colour is the gamut-clipped sRGB result of
//! its OKLCH source.

/// Colour tokens keyed by the role each colour paints.
///
/// Use `gpui_kit::Hsla`: this crate depends only on `gpui-kit`.
pub mod color {
    use gpui_kit::Hsla;

    mod variants;

    pub use variants::{
        ACCENT_15, BLACK_40, BLACK_55, BLUE_500, CHECK_DARK, FIELD_CAPTION, PINK_500, RED_500,
        RED_500_85, ROSE_500, SLIDER_DARK, SLIDER_MID_BRIGHT, SLIDER_MID_CONTRAST, SLIDER_THUMB,
        TEXT_55, TEXT_90, TEXT_DIM_60, TEXT_DIM_80, TOOL_MARK_08, WHITE, WHITE_5, WHITE_10,
        WHITE_20, WHITE_30, WHITE_45, WHITE_45_PCT, WHITE_55, YELLOW_500, ZINC_100, ZINC_300,
    };

    /// `oklch(0.205 0 0)` = `#171717` = rgb(23, 23, 23)
    pub const BG: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.0902,
        a: 1.0,
    };

    /// `oklch(0.19 0 0)` = `#141414` = rgb(20, 20, 20)
    pub const TOPBAR: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.0784,
        a: 1.0,
    };

    /// `oklch(0.235 0 0)` = `#1E1E1E` = rgb(30, 30, 30)
    pub const PANEL: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.1176,
        a: 1.0,
    };

    /// `oklch(0.17 0 0)` = `#0F0F0F` = rgb(15, 15, 15)
    pub const CANVAS: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.0588,
        a: 1.0,
    };

    /// `oklch(0.265 0 0)` = `#252525` = rgb(37, 37, 37)
    pub const FIELD: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.1451,
        a: 1.0,
    };

    /// `oklch(0.34 0 0)` = `#383838` = rgb(56, 56, 56)
    pub const FIELD_BORDER: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.2196,
        a: 1.0,
    };

    /// `oklch(0.3 0 0)` = `#2E2E2E` = rgb(46, 46, 46)
    ///
    /// A background paints this; a border paints [`BORDER`] instead.
    pub const DIVIDER: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.1804,
        a: 1.0,
    };

    /// `oklch(0.32 0 0)` = `#333333` = rgb(51, 51, 51): the colour every border
    /// in Photrez paints.
    ///
    /// The global border colour outranks the per-element colour a component asks
    /// for, so a divider or a white-at-20% edge still lands on #333333. Fills
    /// keep their own token: a divider background still paints [`DIVIDER`]
    /// (#2e2e2e). Measured on four shell baselines, unanimous on every rule:
    ///
    /// | surface | rule | pixels |
    /// |---|---|---|
    /// | `shell-titlebar` | bottom border | #333333 x 1366/1366 |
    /// | `shell-option-bar` | bottom border | #333333 x 781/781 |
    /// | `shell-status-bar` | top border | #333333 x 1366/1366 |
    /// | `shell-right-dock` | left border | #333333 x 750/750 |
    ///
    /// The rail's white-at-20% swatch rings also land on #333333 (98.3% rail
    /// agreement, 927 pixels off), a residue the classifier hides.
    pub const BORDER: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.2,
        a: 1.0,
    };

    /// `oklch(0.22 0 0)` = `#1B1B1B` = rgb(27, 27, 27)
    pub const TOOLBAR: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.1059,
        a: 1.0,
    };

    /// `#1D2026` = rgb(29, 32, 38): the option bar's own overflow and popover
    /// panels. The shared dropdown list uses a different, darker fill.
    pub const BAR_POPOVER: Hsla = Hsla {
        h: 0.6111,
        s: 0.1343,
        l: 0.1314,
        a: 1.0,
    };

    /// `#1B1D22` = rgb(27, 29, 34): the dropdown and option lists. Darker than
    /// the panel it opens from, with a blue cast.
    pub const MENU_LIST: Hsla = Hsla {
        h: 0.619,
        s: 0.1148,
        l: 0.1196,
        a: 1.0,
    };

    /// `rgb(0, 44, 34)`: the deep green behind a quality or snap badge. The
    /// palette's `RED_500`/`YELLOW_500` are theme stops, not these tiers.
    pub const EMERALD_950: Hsla = Hsla {
        h: 0.4621,
        s: 1.0,
        l: 0.0863,
        a: 1.0,
    };

    /// `rgb(251, 44, 54)`: the destructive-action red, painted translucent over
    /// the panel it sits on. Distinct from `danger` (`#ef4444`), which is the
    /// theme's own mid red.
    pub const DESTRUCTIVE: Hsla = Hsla {
        h: 0.992,
        s: 0.9628,
        l: 0.5784,
        a: 1.0,
    };

    /// `#FACC15` = rgb(250, 204, 21): the busy dot in the status bar's save
    /// group. A tier of the palette, not the theme's `YELLOW_500` stop.
    pub const YELLOW_400: Hsla = Hsla {
        h: 0.13319,
        s: 0.95816,
        l: 0.53137,
        a: 1.0,
    };

    /// `#4ADE80` = rgb(74, 222, 128): the saved dot.
    pub const GREEN_400: Hsla = Hsla {
        h: 0.39414,
        s: 0.69159,
        l: 0.58039,
        a: 1.0,
    };

    /// `#F87171` = rgb(248, 113, 113): the failed-save dot, a lighter red than
    /// `RED_500`, which the design keeps for the label and the error text.
    pub const RED_400: Hsla = Hsla {
        h: 0.0,
        s: 0.90604,
        l: 0.70784,
        a: 1.0,
    };

    /// `#4C0519` = rgb(76, 5, 25): the deep rose a printer or save error is
    /// reported on. The design paints it at 20% over the field behind it.
    pub const ROSE_950: Hsla = Hsla {
        h: 0.95305,
        s: 0.87654,
        l: 0.15882,
        a: 1.0,
    };

    /// `#FB7185` = rgb(251, 113, 133): the rose text tier of an error banner.
    pub const ROSE_400: Hsla = Hsla {
        h: 0.97585,
        s: 0.94521,
        l: 0.71373,
        a: 1.0,
    };

    /// `#34D399` = rgb(52, 211, 153): the text tier of a good-quality badge, the
    /// light partner of `EMERALD_950`.
    pub const EMERALD_400: Hsla = Hsla {
        h: 0.43920,
        s: 0.64372,
        l: 0.51569,
        a: 1.0,
    };

    /// `#FBBF24` = rgb(251, 191, 36): the amber text tier of an acceptable
    /// quality badge.
    pub const AMBER_400: Hsla = Hsla {
        h: 0.12016,
        s: 0.96413,
        l: 0.56275,
        a: 1.0,
    };

    /// `#451A03` = rgb(69, 26, 3): the amber badge fill, painted at 40% over the
    /// panel behind it, like `EMERALD_950` and `ROSE_950`.
    pub const AMBER_950: Hsla = Hsla {
        h: 0.05808,
        s: 0.91667,
        l: 0.14118,
        a: 1.0,
    };

    /// `#E15A17` = rgb(225, 90, 23): the tool mark, a darker orange than
    /// `ACCENT` (`#F28E42`). It only appears where the layout draws through an
    /// SVG stroke attribute or a cursor asset, which no token change reaches,
    /// so the two must not be merged.
    pub const TOOL_MARK: Hsla = Hsla {
        h: 0.05528,
        s: 0.81452,
        l: 0.48627,
        a: 1.0,
    };

    /// `oklch(0.3 0 0)` = `#2E2E2E` = rgb(46, 46, 46)
    pub const ROW_ACTIVE: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.1804,
        a: 1.0,
    };

    /// `oklch(0.255 0 0)` = `#232323` = rgb(35, 35, 35)
    #[cfg(test)]
    pub const TAB_ACTIVE: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.1373,
        a: 1.0,
    };

    /// `oklch(0.84 0 0)` = `#CACACA` = rgb(202, 202, 202)
    pub const TEXT: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.7922,
        a: 1.0,
    };

    /// `oklch(0.58 0 0)` = `#7A7A7A` recorded; raised to `#8C8C8C`
    /// = rgb(140, 140, 140) for AA contrast.
    ///
    /// At 122 it measured 3.66:1 to 4.18:1, below the 4.5:1 AA floor. 140 clears
    /// every surface it lands on (worst 4.67:1, on `TAB_ACTIVE`).
    pub const TEXT_DIM: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.5490,
        a: 1.0,
    };

    /// `oklch(0.62 0 0)` = `#868686` = rgb(134, 134, 134)
    pub const ICON: Hsla = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.5255,
        a: 1.0,
    };

    /// `oklch(0.74 0.15 55)` = `#F28E42` = rgb(242, 142, 66)
    pub const ACCENT: Hsla = Hsla {
        h: 0.072,
        s: 0.8713,
        l: 0.6039,
        a: 1.0,
    };

    /// `oklch(0.62 0.2 36)` = `#E44919` = rgb(228, 73, 25)
    pub const BRAND: Hsla = Hsla {
        h: 0.0394,
        s: 0.8024,
        l: 0.4961,
        a: 1.0,
    };
}

/// Static dimensions for the title bar and the menu bar, in pixels.
///
/// Separate from [`dim`]: these surfaces size their own controls.
pub mod title {
    /// 46px header row, border included, leaving 45px of content. The 46px
    /// window-control buttons therefore overflow 0.5px and are clipped.
    pub const HEADER_H: f32 = 46.0;
    pub const LOGO_PAD_L: f32 = 12.0;
    /// macOS logo inset: clears AppKit's traffic lights, which stay pinned
    /// top-left on a transparent title bar. Estimate, unverified: derived from
    /// AppKit's button pitch, not measured.
    pub const LOGO_PAD_L_MACOS: f32 = 78.0;
    pub const LOGO_PAD_R: f32 = 8.0;
    pub const LOGO: f32 = 30.0;
    /// 8px between the logo cell and the menu bar; with the 50px cell this
    /// puts the first trigger at the measured x = 58.
    pub const LEFT_GAP: f32 = 8.0;
    pub const MENU_GAP: f32 = 2.0;
    pub const MENU_H: f32 = 26.0;
    pub const RADIUS: f32 = 4.0;
    pub const MENU_PX: f32 = 10.0;
    pub const MENU_TEXT: f32 = 12.0;
    pub const CENTER_MIN_W: f32 = 16.0;
    pub const CENTER_GAP: f32 = 6.0;
    pub const SEP_TEXT: f32 = 11.0;
    pub const WORDMARK_TEXT: f32 = 11.5;
    pub const UNDO_MR: f32 = 12.0;
    pub const UNDO_GAP: f32 = 2.0;
    pub const UNDO_BTN: f32 = 28.0;
    pub const RULE_MX: f32 = 4.0;
    pub const RULE_H: f32 = 14.0;
    pub const WINDOW_BTN_W: f32 = 44.0;
    /// 46px: the full header height, not the 45px content box.
    pub const WINDOW_BTN_H: f32 = 46.0;
    pub const ICON_16: f32 = 16.0;
    pub const ICON_15: f32 = 15.0;
    pub const ICON_12: f32 = 12.0;
}

/// Static dimensions for the tool rail, in pixels.
///
/// Resolved at a 16px root: 0.125rem = 2px, 0.5rem = 8px.
pub mod dim {
    pub const RAIL_W: f32 = 52.0;
    pub const RAIL_PY: f32 = 8.0;
    pub const RAIL_GAP: f32 = 2.0;
    pub const TOOL_BTN: f32 = 36.0;
    /// 5px tool-button corner. Deliberately *not* the theme's 0.375rem radius
    /// scale; this component hardcodes 5px.
    pub const TOOL_BTN_RADIUS: f32 = 5.0;
    pub const ICON: f32 = 18.0;
    pub const DIVIDER_H: f32 = 1.0;
    pub const DIVIDER_W: f32 = 24.0;
    pub const DIVIDER_MB: f32 = 4.0;
    pub const SWATCH_BOX: f32 = 38.0;
    pub const SWATCH_MY: f32 = 8.0;
    pub const SWATCH: f32 = 28.0;
    pub const SWAP_OFFSET: f32 = -6.0;
    pub const SWAP_BTN: f32 = 16.0;
    pub const SWAP_ICON: f32 = 10.0;
    pub const TRIANGLE_INSET: f32 = 4.0;
    pub const TRIANGLE: f32 = 5.0;
}

/// Test-only HSL to 8-bit RGB, matching the pixel a capture compares.
#[cfg(test)]
pub(crate) fn hsla_to_rgb(colour: gpui_kit::Hsla) -> (u8, u8, u8) {
    fn sector(p: f32, q: f32, mut t: f32) -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            return p + (q - p) * 6.0 * t;
        }
        if t < 0.5 {
            return q;
        }
        if t < 2.0 / 3.0 {
            return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
        }
        p
    }
    let gpui_kit::Hsla { h, s, l, a: _ } = colour;
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    (
        (sector(p, q, h + 1.0 / 3.0) * 255.0).round() as u8,
        (sector(p, q, h) * 255.0).round() as u8,
        (sector(p, q, h - 1.0 / 3.0) * 255.0).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::{color, dim, hsla_to_rgb, title};

    /// Bar popovers paint `#1D2026`, one step above the bar and apart from the
    /// shared dropdown list.
    #[test]
    fn bar_popover_paints_the_pinned_fill() {
        assert_eq!(hsla_to_rgb(color::BAR_POPOVER), (29, 32, 38));
        assert_eq!(hsla_to_rgb(color::TOOLBAR), (27, 27, 27));
    }

    /// Lists sit a step below the panel they open from, so `PANEL` is no
    /// substitute.
    #[test]
    fn menu_list_paints_the_pinned_fill() {
        assert_eq!(hsla_to_rgb(color::MENU_LIST), (27, 29, 34));
        assert_eq!(hsla_to_rgb(color::PANEL), (30, 30, 30));
    }

    /// `TOOL_MARK` and `ACCENT` are different oranges, drawn by different
    /// constructions, so they must not merge.
    #[test]
    fn tool_mark_is_not_the_theme_accent() {
        assert_eq!(hsla_to_rgb(color::TOOL_MARK), (225, 90, 23));
        assert_eq!(hsla_to_rgb(color::ACCENT), (242, 142, 66));
    }

    /// The save dots paint at full opacity, so the tier is the pixel.
    #[test]
    fn save_state_dots_paint_their_palette_tiers() {
        assert_eq!(hsla_to_rgb(color::YELLOW_400), (250, 204, 21));
        assert_eq!(hsla_to_rgb(color::GREEN_400), (74, 222, 128));
        assert_eq!(hsla_to_rgb(color::RED_400), (248, 113, 113));
    }

    /// The error banner composites rose at 20% over the field behind it, so the
    /// capture sees the composited pixel.
    #[test]
    fn error_banner_tier_composites_over_the_field() {
        assert_eq!(hsla_to_rgb(color::ROSE_400), (251, 113, 133));
        let field = hsla_to_rgb(color::FIELD);
        let rose = hsla_to_rgb(color::ROSE_950);
        let a = 0.2_f32;
        let mix = |t: u8, base: u8| (t as f32 * a + base as f32 * (1.0 - a)).round() as u8;
        assert_eq!(field, (37, 37, 37));
        assert_eq!(
            (
                mix(rose.0, field.0),
                mix(rose.1, field.1),
                mix(rose.2, field.2)
            ),
            (45, 31, 35)
        );
    }

    /// Badge and destructive tiers paint translucent over the panel.
    #[test]
    fn badge_and_destructive_tiers_composite_over_the_panel() {
        let panel = hsla_to_rgb(color::PANEL);
        let over = |tier: (u8, u8, u8), a: f32| {
            let mix = |t: u8, base: u8| (t as f32 * a + base as f32 * (1.0 - a)).round() as u8;
            (
                mix(tier.0, panel.0),
                mix(tier.1, panel.1),
                mix(tier.2, panel.2),
            )
        };
        assert_eq!(hsla_to_rgb(color::EMERALD_950), (0, 44, 34));
        assert_eq!(over((0, 44, 34), 0.4), (18, 36, 32));
        assert_eq!(hsla_to_rgb(color::DESTRUCTIVE), (251, 44, 54));
        assert_eq!(over((251, 44, 54), 0.1), (52, 31, 32));
    }

    /// `ACCENT` and `BRAND` carry chroma that sits marginally outside sRGB, so
    /// the tokens hold the clipped sRGB result, not the raw OKLCH values.
    #[test]
    fn accent_and_brand_are_clipped_not_raw_oklch() {
        // Clipped sRGB: oklch(0.74 0.15 55) -> #F28E42 -> HSL.
        assert_eq!(color::ACCENT.h, 0.072);
        assert_eq!(color::ACCENT.s, 0.8713);
        assert_eq!(color::ACCENT.l, 0.6039);

        // Clipped sRGB: oklch(0.62 0.2 36) -> #E44919 -> HSL.
        assert_eq!(color::BRAND.h, 0.0394);
        assert_eq!(color::BRAND.s, 0.8024);
        assert_eq!(color::BRAND.l, 0.4961);
    }

    /// Pins exact colours and the measured shell geometry against silent drift.
    #[test]
    fn core_values_are_pinned() {
        assert_eq!(color::BG.l, 0.0902);
        assert_eq!(color::PANEL.l, 0.1176);
        assert_eq!(color::CANVAS.l, 0.0588);
        assert_eq!(color::TEXT.l, 0.7922);
        // Raised from the recorded 0.4784 (#7A7A7A) for AA contrast.
        assert_eq!(color::TEXT_DIM.l, 0.5490);
        assert_eq!(color::ICON.l, 0.5255);
        assert_eq!(color::DIVIDER.l, 0.1804);
        // The global border override that every border actually paints.
        assert_eq!(color::BORDER.l, 0.2);
        assert_eq!(color::WHITE.l, 1.0);
        // The crop bar's faded Apply: ACCENT at 15% (the resting capture
        // blends to 59/44/33 over the 27 bar; the pixel pen reads 58/43/32).
        assert_eq!(color::ACCENT_15.h, 0.072);
        assert_eq!(color::ACCENT_15.s, 0.8713);
        assert_eq!(color::ACCENT_15.l, 0.6039);
        assert_eq!(color::ACCENT_15.a, 0.15);

        assert_eq!(title::HEADER_H, 46.0);
        assert_eq!(dim::RAIL_W, 52.0);
        assert_eq!(dim::TOOL_BTN, 36.0);
        assert_eq!(dim::SWATCH, 28.0);
        assert_eq!(dim::RAIL_PY, 8.0);
    }

    /// `TEXT_DIM` must clear WCAG AA (4.5:1) on every dark surface it lands on.
    #[test]
    fn text_dim_meets_aa_on_dark_surfaces() {
        // HSL greys only: h and s are 0, so one channel is the RGB value WCAG
        // needs.
        fn luminance(channel: f32) -> f32 {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        }
        fn ratio(a: f32, b: f32) -> f32 {
            let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
            (hi + 0.05) / (lo + 0.05)
        }

        let text = luminance(color::TEXT_DIM.l);
        for (name, surface) in [
            ("PANEL", color::PANEL.l),
            ("TOOLBAR", color::TOOLBAR.l),
            ("TAB_ACTIVE", color::TAB_ACTIVE.l),
            ("BG", color::BG.l),
        ] {
            let measured = ratio(text, luminance(surface));
            assert!(
                measured >= 4.5,
                "TEXT_DIM on {name} measures {measured:.2}:1, below AA 4.5:1"
            );
        }
    }
}
